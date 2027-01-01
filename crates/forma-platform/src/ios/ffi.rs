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
            if props.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "IOSurface 属性字典创建失败".to_owned(),
                });
            }
            let status = CVPixelBufferCreate(
                ptr::null(),
                width as usize,
                height as usize,
                K_CVPIXEL_FORMAT_32BGRA,
                props,
                &mut buffer,
            );
            CFRelease(props.cast());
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
        // SAFETY: `self.0` is a live `CVPixelBuffer` uniquely owned by `OwnedPixelBuffer` until
        // `Drop`; unlocked unconditionally on exit below.
        let status = unsafe { CVPixelBufferLockBaseAddress(self.0, K_CVPIXELBUFFER_LOCK_NONE) };
        if status != K_CVRETURN_SUCCESS {
            return Err(FormaError::InvalidOperation {
                reason: format!("CVPixelBufferLockBaseAddress 失败({status})"),
            });
        }
        // SAFETY: `CVPixelBufferLockBaseAddress(self.0, ...)` just returned `K_CVRETURN_SUCCESS`
        // and stays locked until after the copy.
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
            let height_usize =
                usize::try_from(height).map_err(|_| FormaError::InvalidOperation {
                    reason: format!("iOS blit height 溢出({height})"),
                })?;
            let span = crate::common::blit::checked_blit_span(
                "CVPixelBuffer",
                width,
                height,
                stride_bytes,
                buf_height,
                0,
                height_usize,
                bgra.len(),
            )?;
            for y in span.copy_y0..span.copy_y1 {
                let (source_start, source_end, dst_offset) =
                    span.row_offsets("iOS", y, bgra.len())?;
                // SAFETY: 已校验目标非空、`stride_bytes >= row_bytes`、`height <= buf_height`
                // 及源/目标偏移均无溢出且未越界。
                unsafe {
                    let destination = target.add(dst_offset);
                    std::ptr::copy_nonoverlapping(
                        bgra[source_start..source_end].as_ptr(),
                        destination,
                        span.row_bytes,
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
// SAFETY: caller guarantees any non-null `ptr` points to a live `CALayer` for the attach lifetime.
pub unsafe fn layer_handle_from_raw(ptr: *mut c_void) -> Option<OpaqueLayerHandle> {
    OpaqueLayerHandle::from_raw_addr(ptr as usize)
}

/// Queries `UIScreen.mainScreen.potentialEDRHeadroom > 1.0` (iOS 16+) guarded by `respondsToSelector:`.
/// Returns `false` when unavailable or non-finite.
#[cfg(all(feature = "gpu", target_os = "ios"))]
fn query_screen_supports_edr() -> bool {
    #[cfg(target_pointer_width = "64")]
    type CGFloat = f64;
    #[cfg(target_pointer_width = "32")]
    type CGFloat = f32;

    type MsgSendRetPtr = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type MsgSendResponds = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> u8;
    type MsgSendRetCGFloat = unsafe extern "C" fn(*mut c_void, *mut c_void) -> CGFloat;

    // SAFETY: Runs on main thread via `screen_gpu_config`; class/object/selector pointers are
    // null-checked and guarded by `respondsToSelector:`; non-variadic arm64/x86_64 Apple ABI
    // signatures match `+[UIScreen mainScreen]` and `-(CGFloat)potentialEDRHeadroom` (iOS SDK `UIScreen.h:103`).
    unsafe {
        let sel_responds = sel_registerName(c"respondsToSelector:".as_ptr());
        let cls = objc_getClass(c"UIScreen".as_ptr());
        let sel_main = sel_registerName(c"mainScreen".as_ptr());
        let sel_edr = sel_registerName(c"potentialEDRHeadroom".as_ptr());
        if sel_responds.is_null() || cls.is_null() || sel_main.is_null() || sel_edr.is_null() {
            return false;
        }
        let responds_fn: MsgSendResponds = core::mem::transmute(objc_msgSend as *const ());
        if responds_fn(cls, sel_responds, sel_main) == 0 {
            return false;
        }
        let ret_ptr: MsgSendRetPtr = core::mem::transmute(objc_msgSend as *const ());
        let screen = ret_ptr(cls, sel_main);
        if screen.is_null() || responds_fn(screen, sel_responds, sel_edr) == 0 {
            return false;
        }
        let ret_cgfloat: MsgSendRetCGFloat = core::mem::transmute(objc_msgSend as *const ());
        let headroom = ret_cgfloat(screen, sel_edr);
        headroom.is_finite() && headroom > 1.0
    }
}

/// Probes `UIScreen.mainScreen.traitCollection.displayGamut` for DisplayP3 and
/// `potentialEDRHeadroom` for EDR, honoring `FORMA_COLOR_SPACE` overrides (`SPEC-V5-04-R3`, `IC-07`).
#[cfg(all(feature = "gpu", target_os = "ios"))]
pub(crate) fn screen_gpu_config() -> forma_render::GpuWindowConfig {
    // Verified in iOS SDK `UIInterface.h`: `UIDisplayGamutUnspecified = -1`, `SRGB = 0`, `P3 = 1`.
    const UI_DISPLAY_GAMUT_P3: isize = 1;

    type MsgSendRetPtr = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type MsgSendResponds = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> u8;
    type MsgSendRetIsize = unsafe extern "C" fn(*mut c_void, *mut c_void) -> isize;

    // SAFETY: Caller runs on the main thread; every ObjC class/object/selector pointer is
    // null-checked and every instance selector is guarded by `respondsToSelector:`; each
    // `objc_msgSend` cast matches the exact non-variadic arm64/x86_64 Apple ABI signature.
    let supports_p3 = unsafe {
        let sel_responds = sel_registerName(c"respondsToSelector:".as_ptr());
        let cls = objc_getClass(c"UIScreen".as_ptr());
        let sel_main = sel_registerName(c"mainScreen".as_ptr());
        let sel_traits = sel_registerName(c"traitCollection".as_ptr());
        let sel_gamut = sel_registerName(c"displayGamut".as_ptr());
        if sel_responds.is_null()
            || cls.is_null()
            || sel_main.is_null()
            || sel_traits.is_null()
            || sel_gamut.is_null()
        {
            false
        } else {
            let responds_fn: MsgSendResponds = core::mem::transmute(objc_msgSend as *const ());
            let ret_ptr: MsgSendRetPtr = core::mem::transmute(objc_msgSend as *const ());
            let ret_isize: MsgSendRetIsize = core::mem::transmute(objc_msgSend as *const ());
            if responds_fn(cls, sel_responds, sel_main) == 0 {
                false
            } else {
                let screen = ret_ptr(cls, sel_main);
                if screen.is_null() || responds_fn(screen, sel_responds, sel_traits) == 0 {
                    false
                } else {
                    let traits = ret_ptr(screen, sel_traits);
                    if traits.is_null() || responds_fn(traits, sel_responds, sel_gamut) == 0 {
                        false
                    } else {
                        ret_isize(traits, sel_gamut) == UI_DISPLAY_GAMUT_P3
                    }
                }
            }
        }
    };
    let supports_edr = query_screen_supports_edr();
    crate::common::resolve_apple_gpu_window_config(supports_p3, supports_edr)
}

#[cfg(all(feature = "gpu", not(target_os = "ios")))]
pub(crate) fn screen_gpu_config() -> forma_render::GpuWindowConfig {
    forma_render::GpuWindowConfig::default()
}

/// 将 `IosSurface` 持有的 `CAMetalLayer` 安全句柄挂接到 `GpuWindowBackend`。
///
/// 内部寿命契约由 `ios::surface::IosSurface` 唯一维护:
/// - `layer` 须指向当前打开窗口的存活 `CAMetalLayer`;
/// - `IosSurface` 将 `gpu_backend` 置于首位声明,并在 `close()` / `Drop` 中先释放后端再释放窗口记录。
#[cfg(feature = "gpu")]
pub(crate) fn attach_gpu_window(
    layer: OpaqueLayerHandle,
    width: u16,
    height: u16,
    config: forma_render::GpuWindowConfig,
) -> Result<forma_render::GpuWindowBackend, FormaError> {
    let source = forma_render::GpuSurfaceSource::AppleMetalLayer {
        layer_ptr: layer.addr() as u64,
    };
    // SAFETY: 宿主经 `unsafe fn layer_handle_from_raw` 保证非空 `CAMetalLayer` 在窗口存活期有效;
    // `IosSurface` 确保 `gpu_backend` 在 `close()` / `Drop` 中先于窗口句柄销毁。
    unsafe { forma_render::GpuWindowBackend::attach_with_config(source, width, height, config) }
}

#[cfg(all(feature = "gpu", target_os = "ios"))]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceExtendedLinearDisplayP3: *const c_void;
    static kCGColorSpaceDisplayP3: *const c_void;
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *const c_void;
    fn CGColorSpaceRelease(space: *const c_void);
}

/// Configures `CAMetalLayer` EDR flag and CoreGraphics colorspace without pulling in `objc2`
/// (`SPEC-V4-06-R2`). Guards every `CAMetalLayer` selector with `respondsToSelector:` because
/// `layer_handle_from_raw` only guarantees `CALayer`.
#[cfg(all(feature = "gpu", target_os = "ios"))]
pub(crate) fn configure_metal_layer_color_space(
    layer: OpaqueLayerHandle,
    color_space: forma_render::ColorSpacePreference,
) {
    let obj = layer.addr() as *mut c_void;
    if obj.is_null() {
        return;
    }
    type MsgSendResponds = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> u8;
    type MsgSendSetBool = unsafe extern "C" fn(*mut c_void, *mut c_void, bool);
    type MsgSendSetPtr = unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void);

    // SAFETY: Main-thread caller holds a live `CALayer` inside `IosSurface`; every `objc_msgSend`
    // cast matches the exact non-variadic Objective-C method signature for arm64/x86_64 Apple ABI,
    // `respondsToSelector:` guards `CAMetalLayer`-only selectors, and non-null CGColorSpaceRef is
    // released exactly once after `setColorspace:` retains it.
    unsafe {
        let sel_responds = sel_registerName(c"respondsToSelector:".as_ptr());
        if sel_responds.is_null() {
            return;
        }
        let responds_fn: MsgSendResponds = core::mem::transmute(objc_msgSend as *const ());

        let sel_edr = sel_registerName(c"setWantsExtendedDynamicRangeContent:".as_ptr());
        if !sel_edr.is_null() && responds_fn(obj, sel_responds, sel_edr) != 0 {
            let set_bool: MsgSendSetBool = core::mem::transmute(objc_msgSend as *const ());
            let wants_edr = matches!(
                color_space,
                forma_render::ColorSpacePreference::HdrExtendedLinear
            );
            set_bool(obj, sel_edr, wants_edr);
        }

        let sel_cs = sel_registerName(c"setColorspace:".as_ptr());
        if !sel_cs.is_null() && responds_fn(obj, sel_responds, sel_cs) != 0 {
            let name = match color_space {
                forma_render::ColorSpacePreference::HdrExtendedLinear => {
                    kCGColorSpaceExtendedLinearDisplayP3
                }
                forma_render::ColorSpacePreference::DisplayP3 => kCGColorSpaceDisplayP3,
                forma_render::ColorSpacePreference::SdrSrgb => kCGColorSpaceSRGB,
            };
            if name.is_null() {
                return;
            }
            let cs_ptr = CGColorSpaceCreateWithName(name);
            if !cs_ptr.is_null() {
                let set_ptr: MsgSendSetPtr = core::mem::transmute(objc_msgSend as *const ());
                set_ptr(obj, sel_cs, cs_ptr);
                CGColorSpaceRelease(cs_ptr);
            }
        }
    }
}

/// 创建带 `IOSurface` 空属性字典的 `CVPixelBuffer` 属性表(调用方负责 `CFRelease`)。
// SAFETY: returns a nullable `*const CFDictionary`; caller must null-check and call `CFRelease`.
unsafe fn create_iosurface_properties() -> *const CFDictionary {
    // SAFETY: `empty` is null-checked below (`empty.is_null()`); CFType callbacks retain it so
    // `CFRelease(empty)` won't leave dangling refs in `props`; `keys`/`values` live across
    // `CFDictionaryCreate`; nullable `props` is checked and released by caller (`create`, `:52`).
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

    fn CFLocaleCopyPreferredLanguages() -> *const c_void;
    fn CFArrayGetCount(the_array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
    fn CFStringGetLength(the_string: *const c_void) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut core::ffi::c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
}

const K_CFSTRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// 读取 iOS `CFLocaleCopyPreferredLanguages()` 首项为 UTF-8 字符串。
pub(crate) fn query_system_locale() -> Option<String> {
    // SAFETY: CoreFoundation `CFLocaleCopyPreferredLanguages` follows the Create/Copy rule and
    // returns either null or a CFArray owned by the caller that must be released once.
    let arr = unsafe { CFLocaleCopyPreferredLanguages() };
    if arr.is_null() {
        return None;
    }
    let result = (|| {
        // SAFETY: `arr` is a non-null CFArray returned by `CFLocaleCopyPreferredLanguages`.
        let count = unsafe { CFArrayGetCount(arr) };
        if count <= 0 {
            return None;
        }
        // SAFETY: `0 < count` guarantees index 0 is in bounds; elements are CFString instances.
        let elem = unsafe { CFArrayGetValueAtIndex(arr, 0) };
        if elem.is_null() {
            return None;
        }
        // SAFETY: `elem` is a non-null CFString owned by `arr` for the duration of this call.
        let len = unsafe { CFStringGetLength(elem) };
        if len < 0 {
            return None;
        }
        // SAFETY: `elem` is valid and `len >= 0`.
        let max_len = unsafe { CFStringGetMaximumSizeForEncoding(len, K_CFSTRING_ENCODING_UTF8) };
        if max_len < 0 {
            return None;
        }
        let cap = usize::try_from(max_len).ok()?.checked_add(1)?;
        let cap_isize = isize::try_from(cap).ok()?;
        let mut buf = vec![0u8; cap];
        // SAFETY: `buf` provides `cap_isize` writable bytes for the NUL-terminated UTF-8 output.
        let ok = unsafe {
            CFStringGetCString(
                elem,
                buf.as_mut_ptr().cast::<core::ffi::c_char>(),
                cap_isize,
                K_CFSTRING_ENCODING_UTF8,
            )
        };
        if ok == 0 {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        std::str::from_utf8(&buf[..nul]).ok().map(str::to_owned)
    })();
    // SAFETY: Matches the single owning reference returned by `CFLocaleCopyPreferredLanguages`.
    unsafe { CFRelease(arr) };
    result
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

    fn CVMetalTextureCacheCreate(
        allocator: *const CFAllocator,
        cache_attributes: *const CFDictionary,
        metal_device: *mut c_void,
        texture_attributes: *const CFDictionary,
        cache_out: *mut *mut c_void,
    ) -> c_int;

    fn CVMetalTextureCacheFlush(texture_cache: *mut c_void, options: u64);
}

// ---------------------------------------------------------------------------
// Hybrid native view CoreVideo Metal cache + pure C ObjC runtime (SPEC-V4-06-R1)
//
// Zero `objc2` crate: every `objc_msgSend` call is cast to the exact per-selector
// typed `extern "C" fn(...) -> R` signature (never variadic — arm64 ABI rule).
// ---------------------------------------------------------------------------

const RTLD_LAZY: c_int = 1;

unsafe extern "C" {
    fn dlopen(filename: *const core::ffi::c_char, flags: c_int) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const core::ffi::c_char) -> *mut c_void;
    fn sel_registerName(name: *const core::ffi::c_char) -> *mut c_void;
    fn objc_msgSend();
}

/// RAII handle for `CVMetalTextureCacheRef` (`CFRelease` on `Drop`).
pub(crate) struct OwnedMetalTextureCache(*mut c_void);

impl Drop for OwnedMetalTextureCache {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was created by `CVMetalTextureCacheCreate` and is released exactly once.
            unsafe {
                CVMetalTextureCacheFlush(self.0, 0);
                CFRelease(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

impl OwnedMetalTextureCache {
    /// # Safety
    /// `metal_device`, when non-null, must point to a valid Objective-C `MTLDevice` object
    /// alive for the duration of this call.
    // SAFETY: caller guarantees non-null `metal_device` is a live `MTLDevice` for this call.
    pub(crate) unsafe fn create(metal_device: *mut c_void) -> Result<Self, FormaError> {
        if metal_device.is_null() {
            return Err(forma_runtime::capability_denied(
                "hybrid.ios",
                "null MTLDevice passed to CVMetalTextureCacheCreate",
            ));
        }
        let mut out: *mut c_void = ptr::null_mut();
        // SAFETY: Caller guarantees `metal_device` is a valid `MTLDevice` and `out` is a valid stack pointer.
        let rc = unsafe {
            CVMetalTextureCacheCreate(
                ptr::null(),
                ptr::null(),
                metal_device,
                ptr::null(),
                &mut out,
            )
        };
        if rc != K_CVRETURN_SUCCESS || out.is_null() {
            return Err(forma_runtime::capability_denied(
                "hybrid.ios",
                format!("CVMetalTextureCacheCreate failed with CVReturn={rc}"),
            ));
        }
        Ok(Self(out))
    }
}

static IOS_WEBKIT_LOADED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

fn ensure_ios_webkit_loaded() -> bool {
    *IOS_WEBKIT_LOADED.get_or_init(|| {
        // SAFETY: Static NUL-terminated framework path with valid `RTLD_LAZY` flag.
        let handle = unsafe {
            dlopen(
                c"/System/Library/Frameworks/WebKit.framework/WebKit".as_ptr(),
                RTLD_LAZY,
            )
        };
        if handle.is_null() {
            return false;
        }
        // SAFETY: Static NUL-terminated Objective-C class name.
        let cls = unsafe { objc_getClass(c"WKWebView".as_ptr()) };
        if cls.is_null() {
            // SAFETY: `handle` is non-null from `dlopen` above and will not be kept.
            unsafe {
                let _ = dlclose(handle);
            }
            return false;
        }
        // Keep handle open for process lifetime so `WKWebView` metadata stays valid.
        true
    })
}

/// Typed `objc_msgSend` helper for `-(void)setHidden:(BOOL)` using exact arm64 ABI signature.
///
/// # Safety
/// `obj`, when non-null, must point to a valid Objective-C object responding to `setHidden:`
/// and must be called on the main thread when mutating UIKit/CALayer instances.
// SAFETY: caller guarantees non-null `obj` responds to `setHidden:` on the main thread.
pub(crate) unsafe fn objc_set_hidden(obj: *mut c_void, hidden: bool) -> bool {
    if obj.is_null() {
        return false;
    }
    // SAFETY: Static NUL-terminated selector name.
    let sel = unsafe { sel_registerName(c"setHidden:".as_ptr()) };
    if sel.is_null() {
        return false;
    }
    type MsgSendBool = unsafe extern "C" fn(*mut c_void, *mut c_void, u8);
    // SAFETY: `objc_msgSend` is cast to the exact non-variadic `-(void)setHidden:(BOOL)` signature
    // before invocation, avoiding arm64 variadic ABI UB.
    let f: MsgSendBool = unsafe { core::mem::transmute(objc_msgSend as *const ()) };
    // SAFETY: Caller guarantees `obj` responds to `setHidden:` on the main thread.
    unsafe { f(obj, sel, u8::from(hidden)) };
    true
}

pub(crate) fn ios_hybrid_runtime_available() -> bool {
    ensure_ios_webkit_loaded()
}

#[cfg(all(test, target_os = "ios"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::common::blit::convert_rgba_to_bgra_opaque;

    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        fn CVPixelBufferGetWidth(buffer: *mut CVPixelBuffer) -> usize;
    }

    #[test]
    fn owned_pixel_buffer_create_dimensions_stride_and_drop() {
        let buffer = OwnedPixelBuffer::create(4, 3).unwrap();
        assert!(buffer.as_handle().is_some());
        // SAFETY: `buffer.0` is a live `CVPixelBuffer` returned by `OwnedPixelBuffer::create`.
        let (width, height, stride, locked) = unsafe {
            let lock_status = CVPixelBufferLockBaseAddress(buffer.0, K_CVPIXELBUFFER_LOCK_NONE);
            let width = CVPixelBufferGetWidth(buffer.0);
            let height = CVPixelBufferGetHeight(buffer.0);
            let stride = CVPixelBufferGetBytesPerRow(buffer.0);
            let base = CVPixelBufferGetBaseAddress(buffer.0);
            if lock_status == K_CVRETURN_SUCCESS {
                let _ = CVPixelBufferUnlockBaseAddress(buffer.0, K_CVPIXELBUFFER_LOCK_NONE);
            }
            (
                width,
                height,
                stride,
                lock_status == K_CVRETURN_SUCCESS && !base.is_null(),
            )
        };
        assert!(locked);
        assert_eq!(width, 4);
        assert_eq!(height, 3);
        assert!(stride >= 4 * 4);
        drop(buffer);
    }

    #[test]
    fn owned_pixel_buffer_rejects_zero_and_overflow_dimensions() {
        for (w, h) in [(0, 0), (0, 4), (4, 0), (u32::MAX, u32::MAX)] {
            assert!(
                matches!(
                    OwnedPixelBuffer::create(w, h),
                    Err(FormaError::InvalidOperation { .. })
                ),
                "expected InvalidOperation for {w}x{h}"
            );
        }
    }

    #[test]
    fn layer_handle_from_raw_rejects_null_and_wraps_non_null() {
        // SAFETY: Passing null explicitly verifies the null-pointer rejection path.
        assert_eq!(unsafe { layer_handle_from_raw(ptr::null_mut()) }, None);
        let mut sentinel: u8 = 0;
        let raw = (&raw mut sentinel).cast::<c_void>();
        // SAFETY: `raw` is non-null and never dereferenced by `layer_handle_from_raw`.
        let handle = unsafe { layer_handle_from_raw(raw) }.unwrap();
        assert_eq!(handle.addr(), raw as usize);
    }

    #[test]
    fn blit_bgra_writes_swizzled_rows_respecting_stride() {
        let mut buffer = OwnedPixelBuffer::create(2, 2).unwrap();
        let rgba = [
            255, 0, 128, 12, 10, 20, 30, 0, // row 0
            1, 2, 3, 255, 40, 50, 60, 100, // row 1
        ];
        let mut bgra = Vec::new();
        convert_rgba_to_bgra_opaque(&rgba, &mut bgra);
        buffer.blit_bgra(&bgra, 2, 2).unwrap();

        // SAFETY: `buffer.0` is valid and locked for read-only inspection, then unlocked.
        let (row0, row1) = unsafe {
            let status = CVPixelBufferLockBaseAddress(buffer.0, K_CVPIXELBUFFER_LOCK_NONE);
            assert_eq!(status, K_CVRETURN_SUCCESS);
            let base = CVPixelBufferGetBaseAddress(buffer.0).cast::<u8>();
            assert!(!base.is_null());
            let stride = CVPixelBufferGetBytesPerRow(buffer.0);
            assert!(stride >= 8);
            let r0 = std::slice::from_raw_parts(base, 8).to_vec();
            let r1 = std::slice::from_raw_parts(base.add(stride), 8).to_vec();
            let unlock = CVPixelBufferUnlockBaseAddress(buffer.0, K_CVPIXELBUFFER_LOCK_NONE);
            assert_eq!(unlock, K_CVRETURN_SUCCESS);
            (r0, r1)
        };
        assert_eq!(row0, vec![128, 0, 255, 0xFF, 30, 20, 10, 0xFF]);
        assert_eq!(row1, vec![3, 2, 1, 0xFF, 60, 50, 40, 0xFF]);
    }

    #[test]
    fn blit_bgra_rejects_empty_short_and_oversized_buffers() {
        let mut buffer = OwnedPixelBuffer::create(4, 3).unwrap();
        assert!(matches!(
            buffer.blit_bgra(&[], 4, 3),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            buffer.blit_bgra(&[0u8; 4], 4, 3),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            buffer.blit_bgra(&vec![0u8; 4 * 4 * 4], 4, 4),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            buffer.blit_bgra(&vec![0u8; 1024 * 4], 1024, 1),
            Err(FormaError::InvalidOperation { .. })
        ));
        // Buffer remains unlocked and usable after failed blits.
        buffer.blit_bgra(&vec![0x7Fu8; 4 * 3 * 4], 4, 3).unwrap();
    }
}

//! OHOS 原生 CAPI 绑定(全部 `unsafe` 集中于此;ADR-008/018 受控破例)。
//!
//! 涵盖:
//! - `OH_ArkUI_SurfaceHolder` 表面生命周期回调与 `VK_OHOS_SURFACE` 探测回退(`SPEC-V3-03-R1`);
//! - `OH_NativeWindow` + POSIX `mmap`/`munmap`/`poll`/`close` CPU 回退提交;
//! - `OH_InputMethod` 与 `OH_ArkUI_AccessibilityProvider` CAPI 桥接(`SPEC-V3-03-R2`)。
#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use forma_kernel::{FormaError, PixelBuffer};

use crate::OpaqueWindowHandle;

use crate::harmonyos::framebuffer::{
    OHOS_INVALID_TICK_SENTINEL, OhosVsyncFfi, abort_buffer_if_non_null, copy_rgba_rows_by_stride,
    flush_or_abort_buffer,
};
use crate::harmonyos::ime_a11y::{
    ImeCursorRect, OhosA11yElement, OhosA11yInput, map_ohos_a11y_action, packed_element_id_to_i32,
    scale_a11y_rect_to_px,
};

/// OHOS 原生窗口句柄(不透明)。
pub type OHNativeWindow = c_void;
/// OHOS 原生窗口缓冲句柄(不透明)。
pub type OHNativeWindowBuffer = c_void;

pub(crate) use crate::harmonyos::framebuffer::OH_NATIVE_WINDOW_SUCCESS;
/// `PROT_READ | PROT_WRITE`。
pub const PROT_READ_WRITE: c_int = 0x3;
/// `MAP_SHARED`。
pub const MAP_SHARED: c_int = 0x1;
/// `MAP_FAILED`。
pub const MAP_FAILED: *mut c_void = !0usize as *mut c_void;
/// POSIX `POLLIN`(同步栅栏可读即已发信号)。
pub const POLLIN: i16 = 0x0001;
/// Linux/OHOS musl `EINTR`。
pub const EINTR: c_int = 4;

/// POSIX `struct pollfd`。
#[repr(C)]
pub struct PollFd {
    /// 目标文件描述符。
    pub fd: c_int,
    /// 关心事件掩码。
    pub events: i16,
    /// 返回事件掩码。
    pub revents: i16,
}

/// 从裸 `OHNativeWindow*` 构造安全不透明句柄(空指针返回 `None`)。
///
/// # Safety
/// 调用方须保证非空指针指向有效的 `OHNativeWindow` 实例并在挂接期间存活。
#[must_use]
pub unsafe fn window_handle_from_raw(ptr: *mut OHNativeWindow) -> Option<OpaqueWindowHandle> {
    OpaqueWindowHandle::from_raw_addr(ptr as usize)
}

/// 请求缓冲、等待 `fence_fd`、映射并写入 RGBA 像素后提交。
pub(crate) fn flush_frame(
    window: OpaqueWindowHandle,
    frame: &PixelBuffer,
    fence_timeout_ms: i32,
) -> Result<(), FormaError> {
    let native_window = window.addr() as *mut OHNativeWindow;
    let mut buffer: *mut OHNativeWindowBuffer = ptr::null_mut();
    let mut fence_fd: i32 = -1;
    // SAFETY: `native_window` 由 `attach_window` 传入并保证在窗口打开期间有效。
    let status = unsafe {
        OH_NativeWindow_NativeWindowRequestBuffer(native_window, &mut buffer, &mut fence_fd)
    };
    if status != OH_NATIVE_WINDOW_SUCCESS || buffer.is_null() {
        if fence_fd >= 0 {
            // SAFETY: `fence_fd >= 0` was returned by `RequestBuffer` and is exclusively owned here.
            unsafe { close(fence_fd) };
        }
        return Err(FormaError::InvalidOperation {
            reason: format!("RequestBuffer 失败({status})"),
        });
    }

    let window_addr = native_window as usize;
    let buffer_addr = buffer as usize;
    let abort_cb = |win: usize, buf: usize| {
        // SAFETY: `abort_buffer_if_non_null` checked `win != 0 && buf != 0` and forwards the
        // exact `(window_addr, buffer_addr)` passed from `flush_frame` unchanged, so
        // `win == window_addr` and `buf == buffer_addr` preserve provenance of the live
        // `native_window` (valid while open) and the checked-out `buffer` from `RequestBuffer`
        // above (neither flushed nor aborted yet).
        unsafe {
            OH_NativeWindow_NativeWindowAbortBuffer(
                win as *mut OHNativeWindow,
                buf as *mut OHNativeWindowBuffer,
            )
        }
    };

    // 写入映射缓冲前必须先等待并关闭 fence_fd,确保上一个消费者已释放该缓冲。
    if let Err(err) = wait_and_close_fence(fence_fd, fence_timeout_ms) {
        let _ = abort_buffer_if_non_null(window_addr, buffer_addr, abort_cb);
        return Err(err);
    }

    if let Err(err) = write_buffer(buffer, frame) {
        let _ = abort_buffer_if_non_null(window_addr, buffer_addr, abort_cb);
        return Err(err);
    }

    // fence_fd 已等待并关闭,必须向 FlushBuffer 传入 -1。
    flush_or_abort_buffer(
        window_addr,
        buffer_addr,
        |win, buf| {
            let region = Region {
                rectangles: ptr::null_mut(),
                rect_number: 0,
            };
            // SAFETY: `flush_or_abort_buffer` checked `win != 0 && buf != 0` and forwards the
            // exact `(window_addr, buffer_addr)` passed from `flush_frame` unchanged, so
            // `win == window_addr` and `buf == buffer_addr` preserve provenance of the live
            // `native_window` (valid while open) and the checked-out `buffer`; `region`
            // (`null`, `0`) requests a full-frame present.
            unsafe {
                OH_NativeWindow_NativeWindowFlushBuffer(
                    win as *mut OHNativeWindow,
                    buf as *mut OHNativeWindowBuffer,
                    -1,
                    region,
                )
            }
        },
        abort_cb,
    )
}

fn write_buffer(buffer: *mut OHNativeWindowBuffer, frame: &PixelBuffer) -> Result<(), FormaError> {
    // SAFETY: `buffer` 由 `RequestBuffer` 返回且未 Abort/Flush。
    let handle_ptr = unsafe { OH_NativeWindow_GetBufferHandleFromNative(buffer) };
    if handle_ptr.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "OH_NativeWindow_GetBufferHandleFromNative 返回空指针".to_owned(),
        });
    }
    // SAFETY: `handle_ptr` was checked non-null and originates from a live `OHNativeWindowBuffer`.
    let handle = unsafe { &*handle_ptr };
    let stride = handle.stride.max(0) as usize;
    let map_len = handle.size.max(0) as usize;
    if map_len == 0 || handle.fd < 0 {
        return Err(FormaError::InvalidOperation {
            reason: "BufferHandle 大小或 fd 非法".to_owned(),
        });
    }
    // SAFETY: `handle.fd >= 0` and `map_len > 0` come from a live `BufferHandle`; mapping is unmapped below.
    let mapped = unsafe {
        mmap(
            ptr::null_mut(),
            map_len,
            PROT_READ_WRITE,
            MAP_SHARED,
            handle.fd,
            0,
        )
    };
    if mapped.is_null() || mapped == MAP_FAILED {
        return Err(FormaError::InvalidOperation {
            reason: "mmap 鸿蒙窗口缓冲失败".to_owned(),
        });
    }
    // SAFETY: `mmap` succeeded for `map_len` writable bytes and `dst` is dropped before `munmap`.
    let dst = unsafe { std::slice::from_raw_parts_mut(mapped.cast::<u8>(), map_len) };
    let copy_res = copy_rgba_rows_by_stride(&frame.rgba, frame.width, frame.height, dst, stride);
    // SAFETY: `mapped` and `map_len` match the live `mmap` call above; `dst` is no longer used.
    unsafe { munmap(mapped, map_len) };
    copy_res
}

/// OHOS `BufferHandle` 公共前缀(对齐 OpenHarmony `graphic_surface/buffer_handle.h`)。
#[repr(C)]
pub struct BufferHandle {
    /// 文件描述符(共享内存 fd)。
    pub fd: i32,
    /// 缓冲宽(像素)。
    pub width: i32,
    /// 行跨距(字节)。
    pub stride: i32,
    /// 缓冲高(像素)。
    pub height: i32,
    /// 字节总大小。
    pub size: i32,
    /// 像素格式。
    pub format: i32,
    /// 使用标志。
    pub usage: u64,
    /// 虚拟地址(若已映射)。
    pub vir_addr: *mut c_void,
}

/// OHOS 脏区描述(对齐 OpenHarmony `native_window/external_window.h` 的 `Region`)。
#[repr(C)]
pub struct Region {
    /// 脏矩形数组指针(对应 `rects`;可空 = 全帧)。
    pub rectangles: *mut Rect,
    /// 数组长度(对应 `rectNumber`;0 = 全帧)。
    pub rect_number: i32,
}

/// OHOS 原生矩形。
#[repr(C)]
pub struct Rect {
    /// X 坐标。
    pub x: i32,
    /// Y 坐标。
    pub y: i32,
    /// 宽。
    pub w: u32,
    /// 高。
    pub h: u32,
}

#[link(name = "native_window")]
unsafe extern "C" {
    /// 通过生产者接口请求一块缓冲(out: buffer + fence_fd)。
    pub fn OH_NativeWindow_NativeWindowRequestBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut *mut OHNativeWindowBuffer,
        fence_fd: *mut i32,
    ) -> i32;

    /// 从 `OHNativeWindowBuffer` 获取底层 `BufferHandle`。
    pub fn OH_NativeWindow_GetBufferHandleFromNative(
        buffer: *mut OHNativeWindowBuffer,
    ) -> *mut BufferHandle;

    /// 归还缓冲并提交。
    pub fn OH_NativeWindow_NativeWindowFlushBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut OHNativeWindowBuffer,
        fence_fd: i32,
        region: Region,
    ) -> i32;

    /// 取消已请求但未提交的缓冲(失败路径归还资源)。
    pub fn OH_NativeWindow_NativeWindowAbortBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut OHNativeWindowBuffer,
    ) -> i32;
}

unsafe extern "C" {
    /// POSIX `mmap`。
    pub fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;

    /// POSIX `munmap`。
    pub fn munmap(addr: *mut c_void, length: usize) -> c_int;

    /// POSIX `close`(关闭 `fence_fd`)。
    pub fn close(fd: c_int) -> c_int;

    /// POSIX `poll`(等待同步栅栏 `fence_fd` 就绪)。
    pub fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
}

// ---------------------------------------------------------------------------
// OH_ArkUI_SurfaceHolder & VK_OHOS_SURFACE (SPEC-V3-03-R1)
// ---------------------------------------------------------------------------

/// `OH_ArkUI_SurfaceHolder` 不透明句柄。
pub type ArkUISurfaceHolder = c_void;

#[cfg(all(target_os = "linux", target_env = "ohos"))]
#[link(name = "ace_ndk.z")]
unsafe extern "C" {
    /// 获取底层 `OHNativeWindow`(API 19+ 符号名为 `OH_ArkUI_XComponent_GetNativeWindow`)。
    pub fn OH_ArkUI_XComponent_GetNativeWindow(
        holder: *mut ArkUISurfaceHolder,
    ) -> *mut OHNativeWindow;
}

/// 探测给定 `OHNativeWindow` 是否满足 `VK_OHOS_SURFACE` 建面条件。
///
/// 当前未在 `forma-platform` 直接链接 Vulkan ICD;在真机管线接入前显式返回
/// 错误以触发 [`crate::harmonyos::stage::HarmonySurfaceAdapter`] 自动回退
/// `OH_NativeWindow` CPU 拷贝路径,严禁假成功黑屏。
pub(crate) fn probe_vulkan_ohos_surface(native_window_ptr: u64) -> Result<(), FormaError> {
    if native_window_ptr == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "VK_OHOS_SURFACE 探测收到空 native_window 句柄".to_owned(),
        });
    }
    Err(FormaError::InvalidOperation {
        reason: "VK_OHOS_SURFACE 交换链尚待设备 Vulkan 驱动接线,自动回退 OH_NativeWindow CPU"
            .to_owned(),
    })
}

/// 从 `OH_ArkUI_SurfaceHolder` 查询底层 `OHNativeWindow` 并转为安全不透明句柄。
///
/// # Safety
/// 调用方须保证 `holder` 指向有效且存活的 `ArkUISurfaceHolder`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub unsafe fn surface_holder_native_window(
    holder: *mut ArkUISurfaceHolder,
) -> Option<OpaqueWindowHandle> {
    if holder.is_null() {
        return None;
    }
    // SAFETY: 调用方保证 `holder` 有效;返回空指针时 `window_handle_from_raw` 返回 `None`。
    let raw = unsafe { OH_ArkUI_XComponent_GetNativeWindow(holder) };
    // SAFETY: 透传有效性契约至 `window_handle_from_raw`。
    unsafe { window_handle_from_raw(raw) }
}

// ---------------------------------------------------------------------------
// OH_InputMethod & OH_ArkUI_AccessibilityProvider (SPEC-V3-03-R2)
// ---------------------------------------------------------------------------

/// `OH_InputMethod` 控制器不透明句柄。
pub type InputMethodProxy = c_void;
/// `InputMethod_CursorInfo` 不透明句柄(由 `OH_CursorInfo_Create` 分配,`OH_CursorInfo_Destroy` 释放)。
pub type InputMethodCursorInfo = c_void;
/// `ArkUI_AccessibilityElementInfo` 不透明句柄。
pub type ArkUIAccessibilityElementInfo = c_void;

/// OHOS `ArkUI_AccessibleRect` 无障碍矩形 ABI 结构(单位:物理 `px`)。
#[repr(C)]
pub struct ArkUIA11yRect {
    /// 左 X(px)。
    pub left_top_x: i32,
    /// 顶 Y(px)。
    pub left_top_y: i32,
    /// 右下 X(px)。
    pub right_bottom_x: i32,
    /// 右下 Y(px)。
    pub right_bottom_y: i32,
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
struct CursorInfoGuard(*mut InputMethodCursorInfo);

#[cfg(all(target_os = "linux", target_env = "ohos"))]
impl CursorInfoGuard {
    fn new(rect: &ImeCursorRect) -> Result<Self, FormaError> {
        // SAFETY: `OH_CursorInfo_Create` accepts plain `f64` values and returns NULL on failure.
        let ptr = unsafe {
            OH_CursorInfo_Create(
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            )
        };
        if ptr.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "OH_CursorInfo_Create 返回空指针".to_owned(),
            });
        }
        Ok(Self(ptr))
    }
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
impl Drop for CursorInfoGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` came from `OH_CursorInfo_Create` and is uniquely owned here.
            unsafe { OH_CursorInfo_Destroy(self.0) };
            self.0 = ptr::null_mut();
        }
    }
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
#[link(name = "ohinputmethod")]
unsafe extern "C" {
    /// 创建不透明 `InputMethod_CursorInfo` 实例(对齐 `inputmethod_cursor_info_capi.h`)。
    pub fn OH_CursorInfo_Create(
        left: f64,
        top: f64,
        width: f64,
        height: f64,
    ) -> *mut InputMethodCursorInfo;
    /// 销毁 `InputMethod_CursorInfo` 实例。
    pub fn OH_CursorInfo_Destroy(cursor_info: *mut InputMethodCursorInfo);
    /// 上报最新光标位置以驱动候选窗定位(对齐 `inputmethod_inputmethod_proxy_capi.h`)。
    pub fn OH_InputMethodProxy_NotifyCursorUpdate(
        proxy: *mut InputMethodProxy,
        cursor_info: *mut InputMethodCursorInfo,
    ) -> i32;
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
#[link(name = "ace_ndk.z")]
unsafe extern "C" {
    /// 设置无障碍元素唯一 ID(对齐 `native_interface_accessibility.h` 的 `int32_t`)。
    pub fn OH_ArkUI_AccessibilityElementInfoSetElementId(
        element: *mut ArkUIAccessibilityElementInfo,
        element_id: i32,
    ) -> i32;
    /// 设置无障碍元素组件类型字符串。
    pub fn OH_ArkUI_AccessibilityElementInfoSetComponentType(
        element: *mut ArkUIAccessibilityElementInfo,
        component_type: *const c_char,
    ) -> i32;
    /// 设置无障碍文本名称。
    pub fn OH_ArkUI_AccessibilityElementInfoSetAccessibilityText(
        element: *mut ArkUIAccessibilityElementInfo,
        text: *const c_char,
    ) -> i32;
    /// 设置焦点态。
    pub fn OH_ArkUI_AccessibilityElementInfoSetFocused(
        element: *mut ArkUIAccessibilityElementInfo,
        focused: bool,
    ) -> i32;
    /// 设置启用态。
    pub fn OH_ArkUI_AccessibilityElementInfoSetEnabled(
        element: *mut ArkUIAccessibilityElementInfo,
        enabled: bool,
    ) -> i32;
    /// 设置屏幕空间矩形(物理 `px`)。
    pub fn OH_ArkUI_AccessibilityElementInfoSetScreenRect(
        element: *mut ArkUIAccessibilityElementInfo,
        rect: *mut ArkUIA11yRect,
    ) -> i32;
}

/// 将安全 [`ImeCursorRect`] 经 `OH_CursorInfo_Create` 同步给 `OH_InputMethodProxy`。
///
/// # Safety
/// 调用方须保证 `proxy` 指向有效的 `InputMethodProxy`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub unsafe fn notify_ime_cursor_update(
    proxy: *mut InputMethodProxy,
    rect: &ImeCursorRect,
) -> Result<(), FormaError> {
    if proxy.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "InputMethodProxy 为空指针".to_owned(),
        });
    }
    rect.validate()?;
    let guard = CursorInfoGuard::new(rect)?;
    // SAFETY: `proxy` 非空且由调用方保活,`guard.0` 由 `OH_CursorInfo_Create` 分配并在作用域结束时销毁。
    let rc = unsafe { OH_InputMethodProxy_NotifyCursorUpdate(proxy, guard.0) };
    if rc != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("OH_InputMethodProxy_NotifyCursorUpdate 失败({rc})"),
        });
    }
    Ok(())
}

/// 将纯安全 [`OhosA11yElement`] 写入 `ArkUI_AccessibilityElementInfo`(按 `scale_factor = 1.0`)。
///
/// # Safety
/// 调用方须保证 `target` 指向有效的 `ArkUIAccessibilityElementInfo`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub unsafe fn write_ohos_a11y_element(
    target: *mut ArkUIAccessibilityElementInfo,
    el: &OhosA11yElement,
) -> Result<(), FormaError> {
    // SAFETY: 透传调用方的 `target` 有效性契约。
    unsafe { write_ohos_a11y_element_scaled(target, el, 1.0) }
}

/// 将纯安全 [`OhosA11yElement`] 写入 `ArkUI_AccessibilityElementInfo`,并按 `scale_factor`
/// 将逻辑 dp 矩形换算为物理 `px`。
///
/// # Safety
/// 调用方须保证 `target` 指向有效的 `ArkUIAccessibilityElementInfo`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub unsafe fn write_ohos_a11y_element_scaled(
    target: *mut ArkUIAccessibilityElementInfo,
    el: &OhosA11yElement,
    scale_factor: f32,
) -> Result<(), FormaError> {
    if target.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "ArkUIAccessibilityElementInfo 为空指针".to_owned(),
        });
    }
    let element_id = packed_element_id_to_i32(el.element_id)?;
    let scaled_rect = el
        .rect
        .map(|raw| scale_a11y_rect_to_px(raw, scale_factor))
        .transpose()?;
    if el.rect.is_none() && (!scale_factor.is_finite() || scale_factor <= 0.0) {
        return Err(FormaError::InvalidOperation {
            reason: format!("OHOS 无障碍 scale_factor 非法({scale_factor}),必须为正有限数"),
        });
    }
    let comp =
        CString::new(el.component_type.as_str()).map_err(|_| FormaError::InvalidOperation {
            reason: "无障碍组件类型含 NUL 字节".to_owned(),
        })?;
    let text = CString::new(el.text.as_str()).map_err(|_| FormaError::InvalidOperation {
        reason: "无障碍文本含 NUL 字节".to_owned(),
    })?;
    let check_rc = |name: &str, rc: i32| -> Result<(), FormaError> {
        if rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("{name} 失败({rc})"),
            });
        }
        Ok(())
    };
    // SAFETY: `target` 由调用方保活,`comp`/`text` 在函数作用域内有效,`element_id` 已校验为非负 `i32`。
    check_rc("OH_ArkUI_AccessibilityElementInfoSetElementId", unsafe {
        OH_ArkUI_AccessibilityElementInfoSetElementId(target, element_id)
    })?;
    check_rc(
        "OH_ArkUI_AccessibilityElementInfoSetComponentType",
        unsafe { OH_ArkUI_AccessibilityElementInfoSetComponentType(target, comp.as_ptr()) },
    )?;
    check_rc(
        "OH_ArkUI_AccessibilityElementInfoSetAccessibilityText",
        unsafe { OH_ArkUI_AccessibilityElementInfoSetAccessibilityText(target, text.as_ptr()) },
    )?;
    check_rc("OH_ArkUI_AccessibilityElementInfoSetFocused", unsafe {
        OH_ArkUI_AccessibilityElementInfoSetFocused(target, el.focused)
    })?;
    check_rc("OH_ArkUI_AccessibilityElementInfoSetEnabled", unsafe {
        OH_ArkUI_AccessibilityElementInfoSetEnabled(target, el.enabled)
    })?;
    if let Some([left_top_x, left_top_y, right_bottom_x, right_bottom_y]) = scaled_rect {
        let mut rect = ArkUIA11yRect {
            left_top_x,
            left_top_y,
            right_bottom_x,
            right_bottom_y,
        };
        check_rc("OH_ArkUI_AccessibilityElementInfoSetScreenRect", unsafe {
            OH_ArkUI_AccessibilityElementInfoSetScreenRect(target, &mut rect)
        })?;
    }
    Ok(())
}

/// 从 CAPI 反向无障碍动作回调构造安全 [`OhosA11yInput`]。
pub(crate) fn dispatch_a11y_action_from_capi(
    element_id: i64,
    action_code: u32,
    text_arg: Option<String>,
) -> Result<OhosA11yInput, FormaError> {
    map_ohos_a11y_action(element_id as u64, action_code, text_arg)
}

/// 等待同步栅栏 `fence_fd` 可读并在所有退出路径关闭它。
pub(crate) fn wait_and_close_fence(fence_fd: i32, timeout_ms: i32) -> Result<(), FormaError> {
    if fence_fd < 0 {
        return Ok(());
    }
    let wait_res = wait_fence_fd(fence_fd, timeout_ms);
    // 无论成功、超时还是报错,都关闭 fence_fd 避免 fd 泄漏。
    // SAFETY: `fence_fd >= 0` 由 `RequestBuffer` 交出并归本函数独占关闭一次。
    unsafe {
        let _ = close(fence_fd);
    }
    wait_res
}

fn wait_fence_fd(fence_fd: i32, timeout_ms: i32) -> Result<(), FormaError> {
    // Preserve negative timeouts as POSIX infinite wait (`poll(..., -1)`).
    let deadline =
        (timeout_ms >= 0).then(|| Instant::now() + Duration::from_millis(timeout_ms as u64));
    let mut pfd = PollFd {
        fd: fence_fd,
        events: POLLIN,
        revents: 0,
    };
    loop {
        let wait_ms = match deadline {
            None => -1,
            Some(dl) => {
                let remaining = dl.saturating_duration_since(Instant::now());
                i32::try_from(remaining.as_millis()).unwrap_or(i32::MAX)
            }
        };
        pfd.revents = 0;
        // SAFETY: `pfd` 为栈上有效 `PollFd`,数量恒为 1。
        let rc = unsafe { poll(&mut pfd, 1, wait_ms) };
        if rc > 0 {
            if (pfd.revents & POLLIN) != 0 {
                return Ok(());
            }
            return Err(FormaError::InvalidOperation {
                reason: format!("fence_fd 等待异常(revents={:#x})", pfd.revents),
            });
        }
        if rc == 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("fence_fd 等待超时({timeout_ms}ms)"),
            });
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(EINTR) {
            if deadline.is_none_or(|dl| Instant::now() < dl) {
                continue;
            }
            return Err(FormaError::InvalidOperation {
                reason: format!("fence_fd 等待超时({timeout_ms}ms)"),
            });
        }
        return Err(FormaError::InvalidOperation {
            reason: format!("fence_fd poll 失败({err})"),
        });
    }
}

// ---------------------------------------------------------------------------
// OH_NativeVSync (SPEC-V4-01-R4)
// ---------------------------------------------------------------------------

/// `OH_NativeVSync` 不透明句柄。
pub type OHNativeVSync = c_void;
/// `OH_NativeVSync_RequestFrame` 单次回调签名。
pub type OHNativeVSyncFrameCallback =
    Option<unsafe extern "C" fn(timestamp: i64, data: *mut c_void)>;

#[link(name = "native_vsync")]
unsafe extern "C" {
    /// 创建 `OH_NativeVSync` 实例（`length` 为不含 NUL 的字节长度）。
    pub fn OH_NativeVSync_Create(name: *const c_char, length: u32) -> *mut OHNativeVSync;
    /// 销毁 `OH_NativeVSync` 实例。
    pub fn OH_NativeVSync_Destroy(native_vsync: *mut OHNativeVSync);
    /// 请求下一次 VSync 单次回调。
    pub fn OH_NativeVSync_RequestFrame(
        native_vsync: *mut OHNativeVSync,
        callback: OHNativeVSyncFrameCallback,
        data: *mut c_void,
    ) -> c_int;
    /// 查询标称 VSync 刷新周期（纳秒）。
    pub fn OH_NativeVSync_GetPeriod(native_vsync: *mut OHNativeVSync, period: *mut i64) -> c_int;
}

struct OwnedOhosVsync {
    ptr: *mut OHNativeVSync,
    pending_tick_ns: Arc<AtomicU64>,
}

// SAFETY: `OwnedOhosVsync` holds unique ownership of `ptr`, only accessed while holding
// `OHOS_VSYNCS` mutex and destroyed only after removal and dropping the mutex guard.
// `pending_tick_ns` is an `Arc<AtomicU64>`.
unsafe impl Send for OwnedOhosVsync {}

static OHOS_VSYNCS: OnceLock<Mutex<BTreeMap<u64, OwnedOhosVsync>>> = OnceLock::new();
static NEXT_OHOS_VSYNC_ID: AtomicU64 = AtomicU64::new(1);

fn ohos_vsyncs() -> &'static Mutex<BTreeMap<u64, OwnedOhosVsync>> {
    OHOS_VSYNCS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

unsafe extern "C" fn ohos_vsync_callback(timestamp: i64, data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: Each successful `OH_NativeVSync_RequestFrame` transfers one cloned
    // `Arc<AtomicU64>` ownership into `data` for this single one-shot callback invocation.
    let slot = unsafe { Arc::from_raw(data.cast::<AtomicU64>()) };
    // Non-positive timestamps use OHOS_INVALID_TICK_SENTINEL (u64::MAX), strictly disjoint
    // from 0 (empty) and 1..=i64::MAX (valid monotonic ns).
    let encoded = if timestamp > 0 {
        timestamp as u64
    } else {
        OHOS_INVALID_TICK_SENTINEL
    };
    slot.store(encoded, Ordering::Release);
}

fn ohos_vsync_create() -> u64 {
    let name = c"forma_vsync";
    // SAFETY: `name` is a valid NUL-terminated static C string and `11` is its exact byte length
    // excluding NUL.
    let ptr = unsafe { OH_NativeVSync_Create(name.as_ptr(), 11) };
    if ptr.is_null() {
        return 0;
    }
    let id = NEXT_OHOS_VSYNC_ID.fetch_add(1, Ordering::Relaxed);
    let owned = OwnedOhosVsync {
        ptr,
        pending_tick_ns: Arc::new(AtomicU64::new(0)),
    };
    let mut table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
    table.insert(id, owned);
    id
}

fn ohos_vsync_destroy(handle: u64) {
    let removed = {
        let mut table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
        table.remove(&handle)
    };
    if let Some(owned) = removed {
        // SAFETY: `owned` has been removed from `OHOS_VSYNCS` and the mutex guard is already
        // dropped; `owned.ptr` is uniquely owned here. If OpenHarmony drops a pending callback
        // during destroy without invoking it, that single `Arc<AtomicU64>` leaks once rather
        // than risking a UAF.
        unsafe { OH_NativeVSync_Destroy(owned.ptr) };
    }
}

fn ohos_vsync_get_period_ns(handle: u64) -> Option<u64> {
    let table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
    let owned = table.get(&handle)?;
    let mut period: i64 = 0;
    // SAFETY: `owned.ptr` is live while `table` mutex is held and `period` is a valid stack out-param.
    let rc = unsafe { OH_NativeVSync_GetPeriod(owned.ptr, &mut period) };
    (rc == 0 && period > 0).then_some(period as u64)
}

fn ohos_vsync_request_frame(handle: u64) -> i32 {
    // Keep `OHOS_VSYNCS` locked across async callback registration so a concurrent destroy
    // cannot free `owned.ptr` mid-call.
    let table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(owned) = table.get(&handle) else {
        return -1;
    };
    let data = Arc::into_raw(Arc::clone(&owned.pending_tick_ns))
        .cast_mut()
        .cast::<c_void>();
    // SAFETY: `owned.ptr` is live while `table` mutex is held, `ohos_vsync_callback` matches
    // `OHNativeVSyncFrameCallback`, and ownership of `data` transfers to the callback on `rc == 0`.
    let rc = unsafe { OH_NativeVSync_RequestFrame(owned.ptr, Some(ohos_vsync_callback), data) };
    if rc != 0 {
        // SAFETY: Registration failed, so the callback will never run; reclaim the cloned Arc.
        drop(unsafe { Arc::from_raw(data.cast::<AtomicU64>()) });
    }
    rc
}

fn ohos_vsync_take_frame_ns(handle: u64) -> Option<u64> {
    let slot = {
        let table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
        table.get(&handle).map(|o| Arc::clone(&o.pending_tick_ns))
    }?;
    let raw = slot.swap(0, Ordering::AcqRel);
    (raw != 0).then_some(raw)
}

/// 构造绑定真实 `OH_NativeVSync` CAPI 的 [`OhosVsyncFfi`] 函数表。
pub(crate) fn native_vsync_ffi() -> OhosVsyncFfi {
    OhosVsyncFfi {
        create: ohos_vsync_create,
        destroy: ohos_vsync_destroy,
        get_period_ns: ohos_vsync_get_period_ns,
        request_frame: ohos_vsync_request_frame,
        take_frame_ns: ohos_vsync_take_frame_ns,
        now_ns: crate::monotonic_now_ns,
    }
}

/// 在 OHOS AppSpawn (`normal_hap`) 进程内运行单条 `harmonyos::ffi` 自检用例。
///
/// 仅在非默认 feature `ohos-selftest` 下导出;返回 `1` = 通过、`0` = 失败、
/// `-1` = 索引越界、`-2` = 捕获到 panic(供 `scripts/test-ohos-hap.sh` 经 `dlopen`
/// 在 SELinux 禁止 `execve` 的沙箱内实测 FFI 守卫)。
#[cfg(all(target_os = "linux", target_env = "ohos", feature = "ohos-selftest"))]
#[unsafe(no_mangle)]
pub extern "C" fn forma_ohos_run_ffi_selftest(index: u32) -> i32 {
    std::panic::catch_unwind(|| {
        let res = match index {
            0 => selftest_wait_and_close_fence_negative_fd(),
            1 => selftest_wait_fence_fd_negative_fd_times_out(),
            2 => selftest_null_handle_guards(),
            3 => selftest_dispatch_a11y_action_guards(),
            4 => selftest_stride_and_buffer_validation(),
            _ => return -1,
        };
        i32::from(res.is_ok())
    })
    .unwrap_or(-2)
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_wait_and_close_fence_negative_fd() -> Result<(), &'static str> {
    if wait_and_close_fence(-1, 0).is_err() {
        return Err("wait_and_close_fence(-1, 0) returned Err");
    }
    if wait_and_close_fence(-42, -1).is_err() {
        return Err("wait_and_close_fence(-42, -1) returned Err");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_wait_fence_fd_negative_fd_times_out() -> Result<(), &'static str> {
    let Err(err) = wait_fence_fd(-1, 1) else {
        return Err("wait_fence_fd(-1, 1) unexpectedly succeeded");
    };
    if !matches!(err, FormaError::InvalidOperation { .. }) {
        return Err("wait_fence_fd(-1, 1) returned wrong error variant");
    }
    if !err.to_string().contains("超时") {
        return Err("wait_fence_fd(-1, 1) error message missing timeout text");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_null_handle_guards() -> Result<(), &'static str> {
    let rect =
        ImeCursorRect::new(0.0, 0.0, 2.0, 16.0).map_err(|_| "valid ImeCursorRect rejected")?;
    let el = OhosA11yElement {
        element_id: 1u64 << 32,
        role: 0,
        component_type: "Button".to_owned(),
        text: "ok".to_owned(),
        focused: false,
        enabled: true,
        checked: false,
        expanded: false,
        selected: false,
        rect: Some([10.0, 20.0, 100.0, 40.0]),
    };
    // SAFETY: Passing null explicitly verifies the null-pointer rejection guards.
    let (win_res, sh_res, ime_res, a11y_res, a11y_scaled_res) = unsafe {
        (
            window_handle_from_raw(ptr::null_mut()),
            surface_holder_native_window(ptr::null_mut()),
            notify_ime_cursor_update(ptr::null_mut(), &rect),
            write_ohos_a11y_element(ptr::null_mut(), &el),
            write_ohos_a11y_element_scaled(ptr::null_mut(), &el, 3.0),
        )
    };
    if win_res.is_some() || sh_res.is_some() {
        return Err("null handle unexpectedly returned Some");
    }
    if !matches!(ime_res, Err(FormaError::InvalidOperation { .. }))
        || !matches!(a11y_res, Err(FormaError::InvalidOperation { .. }))
        || !matches!(a11y_scaled_res, Err(FormaError::InvalidOperation { .. }))
    {
        return Err("null IME/a11y guard did not return InvalidOperation");
    }
    if !matches!(
        probe_vulkan_ohos_surface(0),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        probe_vulkan_ohos_surface(0x1000),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("probe_vulkan_ohos_surface did not return InvalidOperation");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_dispatch_a11y_action_guards() -> Result<(), &'static str> {
    use crate::harmonyos::ime_a11y::{OhosSemanticAction, a11y_action_code};

    let mapped = dispatch_a11y_action_from_capi(9, a11y_action_code::CLICK, None)
        .map_err(|_| "CLICK mapping failed")?;
    if a11y_action_code::CLICK != 0x10
        || a11y_action_code::SET_TEXT != 0x4000
        || mapped.node_id != 9
        || mapped.action != OhosSemanticAction::Press
    {
        return Err("CLICK mapping mismatch");
    }
    if !matches!(
        dispatch_a11y_action_from_capi(9, 0x01, None),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("legacy CLICK code 0x01 not rejected");
    }
    if packed_element_id_to_i32((9u64 << 32) | 1).ok() != Some(9)
        || packed_element_id_to_i32(((i32::MAX as u64 + 1) << 32) | 1).is_ok()
    {
        return Err("packed_element_id_to_i32 guard mismatch");
    }
    if scale_a11y_rect_to_px([10.0, 20.0, 100.0, 40.0], 3.0).ok() != Some([30, 60, 330, 180])
        || scale_a11y_rect_to_px([10.0, 20.0, 100.0, 40.0], 0.0).is_ok()
    {
        return Err("scale_a11y_rect_to_px guard mismatch");
    }
    if !matches!(
        dispatch_a11y_action_from_capi(9, a11y_action_code::SET_TEXT, None),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("SET_TEXT without text not rejected");
    }
    if !matches!(
        dispatch_a11y_action_from_capi(9, 0xDEAD, None),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("unknown a11y action code not rejected");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_stride_and_buffer_validation() -> Result<(), &'static str> {
    copy_rgba_rows_by_stride(&[], 0, 0, &mut [], 0).map_err(|_| "zero-sized copy failed")?;

    let src = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    let mut unaligned_dst = vec![0xCCu8; 20];
    copy_rgba_rows_by_stride(&src, 2, 2, &mut unaligned_dst, 10)
        .map_err(|_| "unaligned stride copy failed")?;
    if unaligned_dst[0..8] != src[0..8]
        || unaligned_dst[8..10] != [0xCC, 0xCC]
        || unaligned_dst[10..18] != src[8..16]
        || unaligned_dst[18..20] != [0xCC, 0xCC]
    {
        return Err("unaligned stride copy corrupted bytes");
    }

    let mut aligned_dst = vec![0x55u8; 128];
    copy_rgba_rows_by_stride(&src, 2, 2, &mut aligned_dst, 64)
        .map_err(|_| "64-byte aligned stride copy failed")?;
    if aligned_dst[0..8] != src[0..8]
        || aligned_dst[64..72] != src[8..16]
        || aligned_dst[63] != 0x55
    {
        return Err("64-byte aligned stride copy corrupted bytes");
    }

    if !matches!(
        copy_rgba_rows_by_stride(&src, u32::MAX, 1, &mut aligned_dst, 64),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src, 2, u32::MAX, &mut aligned_dst, 64),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src, 2, 2, &mut unaligned_dst, 7),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src[..15], 2, 2, &mut unaligned_dst, 10),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src, 2, 2, &mut unaligned_dst[..19], 10),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("invalid stride/buffer case was not rejected");
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux", target_env = "ohos"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn wait_and_close_fence_negative_fd_is_immediate_noop() {
        assert_eq!(selftest_wait_and_close_fence_negative_fd(), Ok(()));
    }

    #[test]
    fn wait_fence_fd_negative_fd_times_out_without_blocking() {
        assert_eq!(selftest_wait_fence_fd_negative_fd_times_out(), Ok(()));
    }

    #[test]
    fn null_handle_guards_reject_null_pointers_with_error() {
        assert_eq!(selftest_null_handle_guards(), Ok(()));
    }

    #[test]
    fn dispatch_a11y_action_rejects_unknown_code_and_missing_text() {
        assert_eq!(selftest_dispatch_a11y_action_guards(), Ok(()));
    }

    #[test]
    fn stride_and_buffer_dimension_validation_handles_alignment_edge_cases() {
        assert_eq!(selftest_stride_and_buffer_validation(), Ok(()));
    }
}

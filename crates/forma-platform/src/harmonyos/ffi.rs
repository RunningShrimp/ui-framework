//! OHOS NativeWindow capi 绑定(全部 `unsafe` 集中于此;ADR-008/018 受控破例)。
//!
//! 补齐 `OH_NativeWindow_GetBufferHandleFromNative` + POSIX `mmap`/`munmap`/`close`
//! 以支持真实像素写入与 `fence_fd` 安全释放(零新增外部依赖)。
#![allow(unsafe_code)]
#![allow(dead_code)]

use std::ffi::{c_int, c_void};
use std::ptr;
use std::time::{Duration, Instant};

use forma_kernel::{FormaError, PixelBuffer};
use forma_runtime::OpaqueWindowHandle;

use crate::harmonyos::framebuffer::copy_rgba_rows_by_stride;

/// OHOS 原生窗口句柄(不透明)。
pub type OHNativeWindow = c_void;
/// OHOS 原生窗口缓冲句柄(不透明)。
pub type OHNativeWindowBuffer = c_void;
/// OHOS XComponent 句柄(不透明)。
pub type OHXComponent = c_void;

/// `OH_NativeWindow_*` 成功码。
pub const OH_NATIVE_WINDOW_SUCCESS: i32 = 0;
/// `OH_NativeXComponent_GetXComponentSize` 成功码。
pub const OH_NATIVEXCOMPONENT_RESULT_SUCCESS: i32 = 0;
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
    OpaqueWindowHandle::from_addr(ptr as usize)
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
            unsafe { close(fence_fd) };
        }
        return Err(FormaError::InvalidOperation {
            reason: format!("RequestBuffer 失败({status})"),
        });
    }

    // 写入映射缓冲前必须先等待并关闭 fence_fd,确保上一个消费者已释放该缓冲。
    if let Err(err) = wait_and_close_fence(fence_fd, fence_timeout_ms) {
        unsafe {
            let _ = OH_NativeWindow_NativeWindowAbortBuffer(native_window, buffer);
        }
        return Err(err);
    }

    if let Err(err) = write_buffer(buffer, frame) {
        unsafe {
            let _ = OH_NativeWindow_NativeWindowAbortBuffer(native_window, buffer);
        }
        return Err(err);
    }

    let region = Region {
        rectangles: ptr::null_mut(),
        rect_number: 0,
    };
    // fence_fd 已等待并关闭,必须向 FlushBuffer 传入 -1。
    let status =
        unsafe { OH_NativeWindow_NativeWindowFlushBuffer(native_window, buffer, -1, region) };
    if status != OH_NATIVE_WINDOW_SUCCESS {
        return Err(FormaError::InvalidOperation {
            reason: format!("FlushBuffer 失败({status})"),
        });
    }
    Ok(())
}

fn write_buffer(buffer: *mut OHNativeWindowBuffer, frame: &PixelBuffer) -> Result<(), FormaError> {
    // SAFETY: `buffer` 由 `RequestBuffer` 返回且未 Abort/Flush。
    let handle_ptr = unsafe { OH_NativeWindow_GetBufferHandleFromNative(buffer) };
    if handle_ptr.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "OH_NativeWindow_GetBufferHandleFromNative 返回空指针".to_owned(),
        });
    }
    let handle = unsafe { &*handle_ptr };
    let stride = handle.stride.max(0) as usize;
    let map_len = handle.size.max(0) as usize;
    if map_len == 0 || handle.fd < 0 {
        return Err(FormaError::InvalidOperation {
            reason: "BufferHandle 大小或 fd 非法".to_owned(),
        });
    }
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
    let dst = unsafe { std::slice::from_raw_parts_mut(mapped.cast::<u8>(), map_len) };
    let copy_res = copy_rgba_rows_by_stride(&frame.rgba, frame.width, frame.height, dst, stride);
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
    /// 查询 XComponent 当前尺寸。
    pub fn OH_NativeXComponent_GetXComponentSize(
        component: *mut OHXComponent,
        window: *mut OHNativeWindow,
        width: *mut u64,
        height: *mut u64,
    ) -> i32;

    /// POSIX `mmap`。
    pub fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: isize,
    ) -> *mut c_void;

    /// POSIX `munmap`。
    pub fn munmap(addr: *mut c_void, length: usize) -> c_int;

    /// POSIX `close`(关闭 `fence_fd`)。
    pub fn close(fd: c_int) -> c_int;

    /// POSIX `poll`(等待同步栅栏 `fence_fd` 就绪)。
    pub fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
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
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
    let mut pfd = PollFd {
        fd: fence_fd,
        events: POLLIN,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait_ms = i32::try_from(remaining.as_millis()).unwrap_or(i32::MAX);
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
            if Instant::now() < deadline {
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

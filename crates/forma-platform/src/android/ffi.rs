//! Android NDK 绑定(M7.6 §3;ADR-008/018 受控 `unsafe` 集中处)。
//!
//! 刻意不引入 `jni` / `ndk` crate:直接声明所需 `libandroid` 符号。
//! 补齐 `AInputQueue_getEvent` / `AInputQueue_finishEvent` 以消除 `pump_os()` UB,
//! 以及 `ARect` 供 `ANativeWindow_lock` 传入合法 `in_out_dirty` 矩形。
#![allow(unsafe_code)]
#![allow(dead_code)]

use std::ffi::{c_int, c_void};
use std::ptr;

use forma_kernel::FormaError;
use forma_runtime::WindowId;
use forma_runtime::native::NativeEvent;

use crate::common::blit::BlitSpan;
use crate::{OpaqueInputQueueHandle, OpaqueWindowHandle};

/// 不透明句柄:`ANativeWindow`。
pub type ANativeWindow = c_void;
/// 不透明句柄:`ALooper`。
pub type ALooper = c_void;
/// 不透明句柄:`AInputQueue`。
pub type AInputQueue = c_void;
/// 不透明句柄:`AInputEvent`。
pub type AInputEvent = c_void;

#[cfg(target_os = "android")]
unsafe extern "C" {
    fn __system_property_get(
        name: *const core::ffi::c_char,
        value: *mut core::ffi::c_char,
    ) -> core::ffi::c_int;
}

/// 读取 Android 系统属性 `persist.sys.locale` / `ro.product.locale`（零 `libc` 依赖）。
#[cfg(target_os = "android")]
pub(crate) fn query_system_locale() -> Option<String> {
    const PROP_VALUE_MAX: usize = 92;
    for prop in [c"persist.sys.locale", c"ro.product.locale"] {
        let mut buf = [0u8; PROP_VALUE_MAX];
        // SAFETY: `prop` is a static NUL-terminated C string and `buf` holds `PROP_VALUE_MAX`
        // (92) writable bytes as required by Android Bionic `__system_property_get`.
        let len = unsafe {
            __system_property_get(
                prop.as_ptr().cast::<core::ffi::c_char>(),
                buf.as_mut_ptr().cast::<core::ffi::c_char>(),
            )
        };
        if len > 0 && (len as usize) < PROP_VALUE_MAX {
            if let Ok(s) = std::str::from_utf8(&buf[..len as usize]) {
                if !s.is_empty() {
                    return Some(s.to_owned());
                }
            }
        }
    }
    None
}

#[cfg(not(target_os = "android"))]
pub(crate) fn query_system_locale() -> Option<String> {
    None
}

/// NDK `ARect`(供 `ANativeWindow_lock` 的 `in_out_dirty` 使用)。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ARect {
    /// 左边界(像素,含)。
    pub left: c_int,
    /// 上边界(像素,含)。
    pub top: c_int,
    /// 右边界(像素,不含)。
    pub right: c_int,
    /// 下边界(像素,不含)。
    pub bottom: c_int,
}

/// `ANativeWindow_Buffer`(NDK 定义;lock 时由系统填充)。
#[repr(C)]
pub struct ANativeWindowBuffer {
    /// 宽(像素)。
    pub width: i32,
    /// 高(像素)。
    pub height: i32,
    /// 行跨距(像素,≥ width)。
    pub stride: i32,
    /// 像素格式。
    pub format: i32,
    /// 像素起点。
    pub bits: *mut c_void,
    /// NDK `android/native_window.h` 的六个 `uint32_t` 保留字。
    pub reserved: [u32; 6],
}

/// 不透明 `ALooper` 包装(不向外暴露裸指针)。
pub(crate) struct LooperHandle(*mut ALooper);

impl LooperHandle {
    /// 准备本线程 looper。
    pub(crate) fn prepare() -> Option<Self> {
        // SAFETY: `ALooper_prepare(0)` 返回当前线程 looper 或 null。
        let ptr = unsafe { ALooper_prepare(0) };
        (!ptr.is_null()).then_some(Self(ptr))
    }

    /// 唤醒 looper。
    pub(crate) fn wake(&self) {
        // SAFETY: `self.0` 非空且由 `ALooper_prepare` 返回。
        unsafe { ALooper_wake(self.0) };
    }

    /// 非阻塞轮询一次,返回 ident(`< 0` 表示无事件)。
    pub(crate) fn poll_once(&self) -> c_int {
        let mut out_data: *mut c_void = ptr::null_mut();
        let mut out_fd: i32 = 0;
        let mut out_events: i32 = 0;
        // SAFETY: out 参数指向有效栈局部变量。
        unsafe { ALooper_pollOnce(0, &mut out_fd, &mut out_events, &mut out_data) }
    }

    /// 将输入队列挂接到本 looper。
    pub(crate) fn attach_input_queue(&self, queue: OpaqueInputQueueHandle, ident: c_int) {
        let q = queue.addr() as *mut AInputQueue;
        // SAFETY: 调用方已通过 `attach_input_queue` 提供有效队列句柄。
        unsafe {
            AInputQueue_attachLooper(q, self.0, ident, None, ptr::null_mut());
        }
    }

    /// 将输入队列从 looper 分离(与 `attach_input_queue` 配对)。
    pub(crate) fn detach_input_queue(queue: OpaqueInputQueueHandle) {
        let q = queue.addr() as *mut AInputQueue;
        // SAFETY: 调用方仅对曾挂接且尚未释放的队列调用一次分离。
        unsafe {
            AInputQueue_detachLooper(q);
        }
    }
}

/// 增加 `ANativeWindow` 引用计数,确保存储句柄期间有效。
pub(crate) fn acquire_window(window: OpaqueWindowHandle) {
    let ptr = window.addr() as *mut ANativeWindow;
    // SAFETY: `window` 由 `attach_window` 传入并保证在调用期间有效。
    unsafe { ANativeWindow_acquire(ptr) };
}

/// 释放 `ANativeWindow` 引用计数(与 `acquire_window` 严格配对)。
pub(crate) fn release_window(window: OpaqueWindowHandle) {
    let ptr = window.addr() as *mut ANativeWindow;
    // SAFETY: 与 `acquire_window` 严格配对调用一次。
    unsafe { ANativeWindow_release(ptr) };
}

/// 将 `AndroidSurface` 持有的存活 `ANativeWindow` 挂接到 `GpuWindowBackend`。
#[cfg(all(target_os = "android", feature = "gpu"))]
pub(crate) fn attach_gpu_window(
    window: OpaqueWindowHandle,
    width: u16,
    height: u16,
) -> Result<forma_render::GpuWindowBackend, FormaError> {
    if width == 0 || height == 0 {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: String::from("Android SceneDirect surface size must be non-zero"),
        });
    }
    let source = forma_render::GpuSurfaceSource::AndroidNativeWindow {
        native_window_ptr: window.addr() as u64,
    };
    // SAFETY: `window` 为 `AndroidSurface` 持有的非空且已 `ANativeWindow_acquire` 的句柄；
    // 调用方保证在 `close()`、`resize()` 与 `Drop` 中先析构 `GpuWindowBackend` 再调用
    // `ANativeWindow_release`。
    unsafe { forma_render::GpuWindowBackend::attach(source, width, height) }
}

/// 从裸 `ANativeWindow*` 构造安全不透明句柄(空指针返回 `None`)。
///
/// # Safety
/// 调用方须保证非空指针指向有效的 `ANativeWindow` 并在挂接期间存活。
#[must_use]
// SAFETY: caller guarantees any non-null `ptr` points to a live `ANativeWindow` for the attach lifetime.
pub unsafe fn window_handle_from_raw(ptr: *mut ANativeWindow) -> Option<OpaqueWindowHandle> {
    OpaqueWindowHandle::from_raw_addr(ptr as usize)
}

/// 从裸 `AInputQueue*` 构造安全不透明句柄(空指针返回 `None`)。
///
/// # Safety
/// 调用方须保证非空指针指向有效的 `AInputQueue` 并在挂接期间存活。
#[must_use]
// SAFETY: caller guarantees any non-null `ptr` points to a live `AInputQueue` for the attach lifetime.
pub unsafe fn input_queue_handle_from_raw(ptr: *mut AInputQueue) -> Option<OpaqueInputQueueHandle> {
    OpaqueInputQueueHandle::from_raw_addr(ptr as usize)
}

fn checked_geometry(width: u32, height: u32) -> Option<(i32, i32)> {
    Some((i32::try_from(width).ok()?, i32::try_from(height).ok()?))
}

/// 设置窗口缓冲几何(RGBA_8888)。
pub(crate) fn set_buffers_geometry(window: OpaqueWindowHandle, width: u32, height: u32) -> c_int {
    let Some((w, h)) = checked_geometry(width, height) else {
        return -1;
    };
    let ptr = window.addr() as *mut ANativeWindow;
    // SAFETY: `window` 由 `attach_window` 传入并保证在窗口打开期间有效。
    unsafe { ANativeWindow_setBuffersGeometry(ptr, w, h, WINDOW_FORMAT_RGBA_8888) }
}

/// 排空输入队列事件并经 `map_key` 翻译。
pub(crate) fn drain_input_queue(
    queue: OpaqueInputQueueHandle,
    id: WindowId,
    map_key: fn(i32) -> Option<forma_runtime::native::NativeKey>,
    out: &mut Vec<NativeEvent>,
) {
    let q = queue.addr() as *mut AInputQueue;
    let mut event: *mut AInputEvent = ptr::null_mut();
    // SAFETY: 必须通过 AInputQueue_getEvent + preDispatchEvent + finishEvent 取用与归还事件。
    while unsafe { AInputQueue_getEvent(q, &mut event) } >= 0 {
        if !event.is_null() {
            // 若 IME/系统预分发消费了事件,严禁再次分发或调用 `finishEvent`。
            if unsafe { AInputQueue_preDispatchEvent(q, event) } != 0 {
                event = ptr::null_mut();
                continue;
            }
            let mut translated = Vec::new();
            translate_events(event.cast_const(), id, map_key, &mut translated);
            let handled = i32::from(!translated.is_empty());
            out.extend(translated);
            // SAFETY: `event` came from `AInputQueue_getEvent(q, ...)` above, was checked non-null,
            // and `AInputQueue_preDispatchEvent` returned 0 (not consumed); finish it once.
            unsafe { AInputQueue_finishEvent(q, event, handled) };
        }
        event = ptr::null_mut();
    }
}

/// 纯函数校验 Android blit 格式、几何、stride 与源/目标缓冲容量,拒绝格式不匹配、溢出与越界。
#[allow(clippy::too_many_arguments)]
fn checked_blit_span(
    has_target: bool,
    buffer_format: i32,
    width: u32,
    height: u32,
    buffer_stride: i32,
    buffer_height: i32,
    dirty: ARect,
    rgba_len: usize,
) -> Result<BlitSpan, FormaError> {
    if !has_target {
        return Err(FormaError::InvalidOperation {
            reason: "ANativeWindow_lock 返回空 bits 指针".to_owned(),
        });
    }
    if buffer_format != WINDOW_FORMAT_RGBA_8888 && buffer_format != WINDOW_FORMAT_RGBX_8888 {
        return Err(FormaError::InvalidOperation {
            reason: format!("Android 窗口缓冲格式不支持 4bpp RGBA 拷贝(format={buffer_format})"),
        });
    }
    let stride_px = usize::try_from(buffer_stride).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Android 窗口缓冲 stride 非法({buffer_stride})"),
    })?;
    let stride_bytes = stride_px
        .checked_mul(4)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "Android 窗口缓冲 stride_bytes 溢出".to_owned(),
        })?;
    let buf_height = usize::try_from(buffer_height).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Android 窗口缓冲 height 非法({buffer_height})"),
    })?;
    let y0 = usize::try_from(dirty.top.max(0)).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Android blit dirty_top 溢出({})", dirty.top),
    })?;
    let y1 = usize::try_from(dirty.bottom.max(0)).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Android blit dirty_bottom 溢出({})", dirty.bottom),
    })?;
    crate::common::blit::checked_blit_span(
        "Android",
        width,
        height,
        stride_bytes,
        buf_height,
        y0,
        y1,
        rgba_len,
    )
}

/// 逐行把 RGBA 行缓冲写进窗口(`y0..y1`),传合法 `in_out_dirty` 并严格校验缓冲容量与 stride。
pub(crate) fn blit_rows(
    window: OpaqueWindowHandle,
    rgba: &[u8],
    width: u32,
    height: u32,
    y0: u32,
    y1: u32,
) -> Result<(), FormaError> {
    let clamped_y0 = y0.min(height);
    let clamped_y1 = y1.min(height);
    let right = i32::try_from(width).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Android blit width 超出 i32 范围({width})"),
    })?;
    let top = i32::try_from(clamped_y0).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Android blit y0 超出 i32 范围({clamped_y0})"),
    })?;
    let bottom = i32::try_from(clamped_y1).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Android blit y1 超出 i32 范围({clamped_y1})"),
    })?;
    let win = window.addr() as *mut ANativeWindow;
    let mut buffer = ANativeWindowBuffer {
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        bits: ptr::null_mut(),
        reserved: [0; 6],
    };
    let mut dirty = ARect {
        left: 0,
        top,
        right,
        bottom,
    };
    // SAFETY: `win` 有效,`buffer`/`dirty` 指向有效栈局部变量。
    let status = unsafe { ANativeWindow_lock(win, &mut buffer, &mut dirty) };
    if status != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("ANativeWindow_lock 失败({status})"),
        });
    }
    let target = buffer.bits.cast::<u8>();
    let mut blit_err = None;
    match checked_blit_span(
        !target.is_null(),
        buffer.format,
        width,
        height,
        buffer.stride,
        buffer.height,
        dirty,
        rgba.len(),
    ) {
        Ok(span) => {
            for y in span.copy_y0..span.copy_y1 {
                let (source_start, source_end, dst_offset) =
                    match span.row_offsets("Android", y, rgba.len()) {
                        Ok(offsets) => offsets,
                        Err(err) => {
                            blit_err = Some(err);
                            break;
                        }
                    };
                // SAFETY: `checked_blit_span` 已校验目标指针非空、`stride_bytes >= row_bytes`
                // 且 `copy_y1 * stride_bytes <= capacity`。
                unsafe {
                    let destination = target.add(dst_offset);
                    std::ptr::copy_nonoverlapping(
                        rgba[source_start..source_end].as_ptr(),
                        destination,
                        span.row_bytes,
                    );
                }
            }
        }
        Err(err) => blit_err = Some(err),
    }
    // SAFETY: 与 `ANativeWindow_lock` 成对调用;即使校验失败也必须解锁归还缓冲。
    let status = unsafe { ANativeWindow_unlockAndPost(win) };
    if status != 0 {
        let unlock_reason = format!("ANativeWindow_unlockAndPost 失败({status})");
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

/// Translates an `AInputEvent` into one or more lossless multimodal `NativeEvent`s.
fn translate_events(
    event: *const AInputEvent,
    id: WindowId,
    map_key: fn(i32) -> Option<forma_runtime::native::NativeKey>,
    out: &mut Vec<NativeEvent>,
) {
    if event.is_null() {
        return;
    }
    // SAFETY: `event` originates from `AInputQueue_getEvent` before `finishEvent`; every
    // pointer index passed to `AMotionEvent_get*` is bounds-checked against `pointer_count`.
    unsafe {
        let event_type = AInputEvent_getType(event);
        if event_type == AINPUT_EVENT_TYPE_MOTION {
            let raw_action = AMotionEvent_getAction(event);
            let action = raw_action & AMOTION_EVENT_ACTION_MASK;
            let count = AMotionEvent_getPointerCount(event);
            if count == 0 {
                return;
            }
            let push_sample = |idx: usize, ev_type: forma_kernel::EventType, out: &mut Vec<_>| {
                let pointer_id = AMotionEvent_getPointerId(event, idx).max(0) as u32;
                let tool = AMotionEvent_getToolType(event, idx);
                let kind = match tool {
                    AINPUT_TOOL_TYPE_STYLUS | AINPUT_TOOL_TYPE_ERASER => {
                        forma_kernel::PointerKind::Pen
                    }
                    AINPUT_TOOL_TYPE_MOUSE => forma_kernel::PointerKind::Mouse,
                    _ => forma_kernel::PointerKind::Touch,
                };
                let tilt_rad = AMotionEvent_getAxisValue(event, AMOTION_EVENT_AXIS_TILT, idx);
                let orient_rad =
                    AMotionEvent_getAxisValue(event, AMOTION_EVENT_AXIS_ORIENTATION, idx);
                let tilt_deg = tilt_rad.to_degrees();
                let sample = forma_kernel::PointerSample {
                    pointer_id,
                    kind,
                    button: if ev_type == forma_kernel::EventType::PointerMove {
                        None
                    } else {
                        Some(forma_kernel::MouseButton::Primary)
                    },
                    buttons_mask: if ev_type == forma_kernel::EventType::PointerUp {
                        0
                    } else {
                        0x01
                    },
                    x: AMotionEvent_getAxisValue(event, AMOTION_EVENT_AXIS_X, idx),
                    y: AMotionEvent_getAxisValue(event, AMOTION_EVENT_AXIS_Y, idx),
                    pressure: AMotionEvent_getAxisValue(event, AMOTION_EVENT_AXIS_PRESSURE, idx),
                    tilt_x: tilt_deg * orient_rad.sin(),
                    tilt_y: tilt_deg * orient_rad.cos(),
                    twist: orient_rad.to_degrees(),
                }
                .sanitized();
                out.push(NativeEvent::Pointer {
                    id,
                    event_type: ev_type,
                    sample,
                    modifiers: forma_kernel::Modifiers::NONE,
                });
            };
            match action {
                AMOTION_EVENT_ACTION_DOWN | AMOTION_EVENT_ACTION_POINTER_DOWN => {
                    let idx = ((raw_action & AMOTION_EVENT_ACTION_POINTER_INDEX_MASK)
                        >> AMOTION_EVENT_ACTION_POINTER_INDEX_SHIFT)
                        as usize;
                    if idx < count {
                        push_sample(idx, forma_kernel::EventType::PointerDown, out);
                    }
                }
                AMOTION_EVENT_ACTION_UP | AMOTION_EVENT_ACTION_POINTER_UP => {
                    let idx = ((raw_action & AMOTION_EVENT_ACTION_POINTER_INDEX_MASK)
                        >> AMOTION_EVENT_ACTION_POINTER_INDEX_SHIFT)
                        as usize;
                    if idx < count {
                        push_sample(idx, forma_kernel::EventType::PointerUp, out);
                    }
                }
                AMOTION_EVENT_ACTION_MOVE => {
                    for idx in 0..count {
                        push_sample(idx, forma_kernel::EventType::PointerMove, out);
                    }
                }
                AMOTION_EVENT_ACTION_CANCEL => {
                    for idx in 0..count {
                        let pointer_id = AMotionEvent_getPointerId(event, idx).max(0) as u32;
                        out.push(NativeEvent::PointerCancel { id, pointer_id });
                    }
                }
                _ => {}
            }
        } else if event_type == AINPUT_EVENT_TYPE_KEY {
            let action = AKeyEvent_getAction(event);
            if action == AKEY_EVENT_ACTION_DOWN
                && let Some(key) = map_key(AKeyEvent_getKeyCode(event))
            {
                let meta = AKeyEvent_getMetaState(event);
                out.push(NativeEvent::Key {
                    id,
                    key,
                    pressed: true,
                    modifiers: forma_kernel::Modifiers {
                        shift: (meta & 1) != 0,
                        alt: (meta & 2) != 0,
                        ctrl: (meta & 0x1000) != 0,
                        meta: (meta & 0x1_0000) != 0,
                    },
                });
            }
        }
    }
}

/// `WINDOW_FORMAT_RGBA_8888`。
pub const WINDOW_FORMAT_RGBA_8888: c_int = 1;
/// `WINDOW_FORMAT_RGBX_8888`。
pub const WINDOW_FORMAT_RGBX_8888: c_int = 2;
/// `LOOPER_ID_MAIN`(glue 的 cmdPollSource ident)。
pub const LOOPER_ID_MAIN: c_int = 1;
/// `LOOPER_ID_INPUT`(glue 的 inputPollSource ident)。
pub const LOOPER_ID_INPUT: c_int = 2;
/// `AINPUT_EVENT_TYPE_KEY`。
pub const AINPUT_EVENT_TYPE_KEY: c_int = 1;
/// `AINPUT_EVENT_TYPE_MOTION`。
pub const AINPUT_EVENT_TYPE_MOTION: c_int = 2;
/// `AMOTION_EVENT_ACTION_MASK`。
pub const AMOTION_EVENT_ACTION_MASK: c_int = 0xFF;
/// `AMOTION_EVENT_ACTION_DOWN`。
pub const AMOTION_EVENT_ACTION_DOWN: c_int = 0;
/// `AMOTION_EVENT_ACTION_UP`。
pub const AMOTION_EVENT_ACTION_UP: c_int = 1;
/// `AMOTION_EVENT_ACTION_MOVE`。
pub const AMOTION_EVENT_ACTION_MOVE: c_int = 2;
/// `AMOTION_EVENT_ACTION_CANCEL`。
pub const AMOTION_EVENT_ACTION_CANCEL: c_int = 3;
/// `AMOTION_EVENT_ACTION_POINTER_DOWN`。
pub const AMOTION_EVENT_ACTION_POINTER_DOWN: c_int = 5;
/// `AMOTION_EVENT_ACTION_POINTER_UP`。
pub const AMOTION_EVENT_ACTION_POINTER_UP: c_int = 6;
/// `AMOTION_EVENT_ACTION_POINTER_INDEX_MASK`。
pub const AMOTION_EVENT_ACTION_POINTER_INDEX_MASK: c_int = 0xFF00;
/// `AMOTION_EVENT_ACTION_POINTER_INDEX_SHIFT`。
pub const AMOTION_EVENT_ACTION_POINTER_INDEX_SHIFT: c_int = 8;
/// `AMOTION_EVENT_AXIS_X`。
pub const AMOTION_EVENT_AXIS_X: c_int = 0;
/// `AMOTION_EVENT_AXIS_Y`。
pub const AMOTION_EVENT_AXIS_Y: c_int = 1;
/// `AMOTION_EVENT_AXIS_PRESSURE`。
pub const AMOTION_EVENT_AXIS_PRESSURE: c_int = 2;
/// `AMOTION_EVENT_AXIS_ORIENTATION`。
pub const AMOTION_EVENT_AXIS_ORIENTATION: c_int = 8;
/// `AMOTION_EVENT_AXIS_TILT`。
pub const AMOTION_EVENT_AXIS_TILT: c_int = 25;
/// `AMOTION_TOOL_TYPE_STYLUS`。
pub const AINPUT_TOOL_TYPE_STYLUS: c_int = 2;
/// `AMOTION_TOOL_TYPE_MOUSE`。
pub const AINPUT_TOOL_TYPE_MOUSE: c_int = 3;
/// `AMOTION_TOOL_TYPE_ERASER`。
pub const AINPUT_TOOL_TYPE_ERASER: c_int = 4;
/// `AKEY_EVENT_ACTION_DOWN`。
pub const AKEY_EVENT_ACTION_DOWN: c_int = 0;

#[cfg_attr(target_os = "android", link(name = "android"))]
unsafe extern "C" {
    /// 增加 `ANativeWindow` 引用计数。
    pub fn ANativeWindow_acquire(window: *mut ANativeWindow);
    /// 释放 `ANativeWindow` 引用计数。
    pub fn ANativeWindow_release(window: *mut ANativeWindow);
    /// 设置窗口缓冲几何(RGBA_8888)。
    pub fn ANativeWindow_setBuffersGeometry(
        window: *mut ANativeWindow,
        width: c_int,
        height: c_int,
        format: c_int,
    ) -> c_int;
    /// 锁定窗口缓冲(拿到 stride/bits 后可写)。
    pub fn ANativeWindow_lock(
        window: *mut ANativeWindow,
        buffer: *mut ANativeWindowBuffer,
        in_out_dirty: *mut ARect,
    ) -> c_int;
    /// 解锁并提交(呈现一帧)。
    pub fn ANativeWindow_unlockAndPost(window: *mut ANativeWindow) -> c_int;
    /// 取(或创建)本线程 looper。
    pub fn ALooper_prepare(opts: c_int) -> *mut ALooper;
    /// 轮询事件;返回 ALooper 事件常量或 `ALOOPER_POLL_TIMEOUT`。
    pub fn ALooper_pollOnce(
        timeout_millis: c_int,
        out_fd: *mut c_int,
        out_events: *mut c_int,
        out_data: *mut *mut c_void,
    ) -> c_int;
    /// 轮询并分发全部就绪事件(含回调源)。
    pub fn ALooper_pollAll(
        timeout_millis: c_int,
        out_fd: *mut c_int,
        out_events: *mut c_int,
        out_data: *mut *mut c_void,
    ) -> c_int;
    /// 唤醒 looper。
    pub fn ALooper_wake(looper: *mut ALooper);
    /// 把输入队列挂到 looper。
    pub fn AInputQueue_attachLooper(
        queue: *mut AInputQueue,
        looper: *mut ALooper,
        ident: c_int,
        callback: Option<unsafe extern "C" fn(c_int, c_int, *mut c_void) -> c_int>,
        data: *mut c_void,
    );
    /// 将输入队列从 looper 分离。
    pub fn AInputQueue_detachLooper(queue: *mut AInputQueue);
    /// 在应用消费前让输入法/系统预分发事件(返回非 0 时不得再调用 `finishEvent`)。
    pub fn AInputQueue_preDispatchEvent(queue: *mut AInputQueue, event: *mut AInputEvent) -> c_int;
    /// 从输入队列取出下一个事件(返回 >= 0 表示成功)。
    pub fn AInputQueue_getEvent(queue: *mut AInputQueue, out_event: *mut *mut AInputEvent)
    -> c_int;
    /// 通知系统事件处理完毕(`handled = 1` 表示已消费)。
    pub fn AInputQueue_finishEvent(
        queue: *mut AInputQueue,
        event: *mut AInputEvent,
        handled: c_int,
    );
    /// 事件类型(KEY/MOTION)。
    pub fn AInputEvent_getType(event: *const AInputEvent) -> c_int;
    /// 动作掩码后的动作(DOWN/UP/MOVE/CANCEL/POINTER_DOWN/POINTER_UP)。
    pub fn AMotionEvent_getAction(event: *const AInputEvent) -> c_int;
    /// 当前事件携带的活跃指针数量。
    pub fn AMotionEvent_getPointerCount(event: *const AInputEvent) -> usize;
    /// 指定索引的稳定指针 ID。
    pub fn AMotionEvent_getPointerId(event: *const AInputEvent, pointer_index: usize) -> c_int;
    /// 指定索引的输入工具类型(手指/手写笔/鼠标/橡皮擦)。
    pub fn AMotionEvent_getToolType(event: *const AInputEvent, pointer_index: usize) -> c_int;
    /// 轴值(取 X/Y/PRESSURE/ORIENTATION/TILT)。
    pub fn AMotionEvent_getAxisValue(
        event: *const AInputEvent,
        axis: c_int,
        pointer_index: usize,
    ) -> f32;
    /// 按键码。
    pub fn AKeyEvent_getKeyCode(event: *const AInputEvent) -> c_int;
    /// 按键动作(DOWN/UP)。
    pub fn AKeyEvent_getAction(event: *const AInputEvent) -> c_int;
    /// 按键元状态(AMETA_SHIFT_ON = 1)。
    pub fn AKeyEvent_getMetaState(event: *const AInputEvent) -> c_int;
    /// 窗口像素宽。
    pub fn ANativeWindow_getWidth(window: *const ANativeWindow) -> c_int;
    /// 窗口像素高。
    pub fn ANativeWindow_getHeight(window: *const ANativeWindow) -> c_int;
}

// ---------------------------------------------------------------------------
// Hybrid native view lazy loader (`AHardwareBuffer` / `ASurfaceTransaction`, SPEC-V4-06-R1)
// ---------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod hybrid_ffi {
    use core::ffi::{CStr, c_char, c_int, c_void};
    use std::sync::OnceLock;

    const RTLD_LAZY: c_int = 1;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    // SAFETY: caller guarantees `handle` is a valid `dlopen` handle, `name` is NUL-terminated, and
    // `T` matches a pointer-sized C function/data symbol checked via `size_of::<T>()` below.
    unsafe fn load_sym<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
        if core::mem::size_of::<T>() != core::mem::size_of::<*mut c_void>() {
            return None;
        }
        // SAFETY: Caller passes a valid `dlopen` handle and NUL-terminated symbol name.
        let sym = unsafe { dlsym(handle, name.as_ptr()) };
        if sym.is_null() {
            return None;
        }
        // SAFETY: Checked `size_of::<T>() == size_of::<*mut c_void>()` and non-null symbol pointer.
        Some(unsafe { core::mem::transmute_copy::<*mut c_void, T>(&sym) })
    }

    #[derive(Clone, Copy)]
    pub(crate) struct AndroidHybridApi {
        pub ahb_acquire: unsafe extern "C" fn(*mut c_void),
        pub ahb_release: unsafe extern "C" fn(*mut c_void),
        pub tx_create: unsafe extern "C" fn() -> *mut c_void,
        pub tx_delete: unsafe extern "C" fn(*mut c_void),
        pub tx_apply: unsafe extern "C" fn(*mut c_void),
    }

    /// RAII wrapper ensuring `AHardwareBuffer_release` pairs with acquire on `Drop`.
    pub(crate) struct OwnedHardwareBuffer {
        raw: *mut c_void,
        release: unsafe extern "C" fn(*mut c_void),
    }

    impl Drop for OwnedHardwareBuffer {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                // SAFETY: `self.raw` holds an acquired `AHardwareBuffer` ref released exactly once on drop.
                unsafe { (self.release)(self.raw) };
                self.raw = core::ptr::null_mut();
            }
        }
    }

    static ANDROID_HYBRID_API: OnceLock<Option<AndroidHybridApi>> = OnceLock::new();

    pub(crate) fn api() -> Option<&'static AndroidHybridApi> {
        ANDROID_HYBRID_API
            .get_or_init(|| {
                // SAFETY: Static NUL-terminated shared library name and valid `RTLD_LAZY` flag.
                let handle = unsafe { dlopen(c"libandroid.so".as_ptr(), RTLD_LAZY) };
                if handle.is_null() {
                    return None;
                }
                // SAFETY: `handle` is non-null from `dlopen` above and symbol name is static NUL-terminated ASCII.
                let ahb_acquire = unsafe { load_sym(handle, c"AHardwareBuffer_acquire") };
                // SAFETY: `handle` is non-null from `dlopen` above and symbol name is static NUL-terminated ASCII.
                let ahb_release = unsafe { load_sym(handle, c"AHardwareBuffer_release") };
                // SAFETY: `handle` is non-null from `dlopen` above and symbol name is static NUL-terminated ASCII.
                let tx_create = unsafe { load_sym(handle, c"ASurfaceTransaction_create") };
                // SAFETY: `handle` is non-null from `dlopen` above and symbol name is static NUL-terminated ASCII.
                let tx_delete = unsafe { load_sym(handle, c"ASurfaceTransaction_delete") };
                // SAFETY: `handle` is non-null from `dlopen` above and symbol name is static NUL-terminated ASCII.
                let tx_apply = unsafe { load_sym(handle, c"ASurfaceTransaction_apply") };
                if let (
                    Some(ahb_acquire),
                    Some(ahb_release),
                    Some(tx_create),
                    Some(tx_delete),
                    Some(tx_apply),
                ) = (ahb_acquire, ahb_release, tx_create, tx_delete, tx_apply)
                {
                    // Keep `handle` open for process lifetime so resolved function pointers stay valid.
                    Some(AndroidHybridApi {
                        ahb_acquire,
                        ahb_release,
                        tx_create,
                        tx_delete,
                        tx_apply,
                    })
                } else {
                    // SAFETY: Close uncached handle when any required symbol is missing.
                    unsafe {
                        let _ = dlclose(handle);
                    }
                    None
                }
            })
            .as_ref()
    }
}

#[cfg(target_os = "android")]
pub(crate) fn android_hybrid_symbols_available() -> bool {
    hybrid_ffi::api().is_some()
}

#[cfg(test)]
mod tests {
    use super::{
        ANativeWindowBuffer, ARect, BlitSpan, WINDOW_FORMAT_RGBA_8888, WINDOW_FORMAT_RGBX_8888,
        checked_blit_span, checked_geometry,
    };
    use forma_kernel::FormaError;
    use std::mem::{offset_of, size_of};

    #[test]
    fn window_lock_buffer_matches_ndk_layout() {
        let pointer = size_of::<*mut std::ffi::c_void>();
        assert_eq!(size_of::<ANativeWindowBuffer>(), 40 + pointer);
        assert_eq!(offset_of!(ANativeWindowBuffer, bits), 16);
        assert_eq!(offset_of!(ANativeWindowBuffer, reserved), 16 + pointer);
    }

    #[test]
    fn checked_blit_span_rejects_null_overflow_and_undersized_buffers() {
        let rect = |top, bottom| ARect {
            left: 0,
            top,
            right: 4,
            bottom,
        };
        assert!(matches!(
            checked_blit_span(false, WINDOW_FORMAT_RGBA_8888, 4, 2, 4, 2, rect(0, 2), 32),
            Err(FormaError::InvalidOperation { .. })
        ));
        // Reject non-4bpp formats (e.g. RGB_565 = 4 or uninitialized = 0) before copy.
        assert!(matches!(
            checked_blit_span(true, 4, 4, 2, 4, 2, rect(0, 2), 32),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(true, 0, 4, 2, 4, 2, rect(0, 2), 32),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(
                true,
                WINDOW_FORMAT_RGBA_8888,
                u32::MAX,
                2,
                i32::MAX,
                2,
                rect(0, 2),
                32
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(
                true,
                WINDOW_FORMAT_RGBA_8888,
                1,
                1,
                i32::MAX,
                i32::MAX,
                rect(0, 1),
                4
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(true, WINDOW_FORMAT_RGBA_8888, 4, 2, 3, 2, rect(0, 2), 32),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(true, WINDOW_FORMAT_RGBA_8888, 4, 2, -1, 2, rect(0, 2), 32),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(true, WINDOW_FORMAT_RGBA_8888, 4, 4, 4, 2, rect(0, 4), 64),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(true, WINDOW_FORMAT_RGBA_8888, 4, 2, 4, 2, rect(2, 1), 32),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            checked_blit_span(true, WINDOW_FORMAT_RGBA_8888, 4, 2, 4, 2, rect(0, 2), 31),
            Err(FormaError::InvalidOperation { .. })
        ));
        let expected = Ok(BlitSpan {
            row_bytes: 16,
            stride_bytes: 32,
            copy_y0: 0,
            copy_y1: 2,
        });
        assert_eq!(
            checked_blit_span(true, WINDOW_FORMAT_RGBA_8888, 4, 2, 8, 2, rect(0, 2), 32),
            expected
        );
        assert_eq!(
            checked_blit_span(true, WINDOW_FORMAT_RGBX_8888, 4, 2, 8, 2, rect(0, 2), 32),
            expected
        );
    }

    #[test]
    fn checked_geometry_rejects_i32_overflow() {
        assert_eq!(checked_geometry(320, 240), Some((320, 240)));
        assert_eq!(checked_geometry(u32::MAX, 240), None);
        assert_eq!(checked_geometry(320, (i32::MAX as u32) + 1), None);
    }
}

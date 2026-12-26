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
use forma_runtime::native::NativeEvent;
use forma_runtime::{OpaqueInputQueueHandle, OpaqueWindowHandle, WindowId};

/// 不透明句柄:`ANativeWindow`。
pub type ANativeWindow = c_void;
/// 不透明句柄:`ALooper`。
pub type ALooper = c_void;
/// 不透明句柄:`AInputQueue`。
pub type AInputQueue = c_void;
/// 不透明句柄:`AInputEvent`。
pub type AInputEvent = c_void;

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
}

/// 从裸 `ANativeWindow*` 构造安全不透明句柄(空指针返回 `None`)。
///
/// # Safety
/// 调用方须保证非空指针指向有效的 `ANativeWindow` 并在挂接期间存活。
#[must_use]
pub unsafe fn window_handle_from_raw(ptr: *mut ANativeWindow) -> Option<OpaqueWindowHandle> {
    OpaqueWindowHandle::from_addr(ptr as usize)
}

/// 从裸 `AInputQueue*` 构造安全不透明句柄(空指针返回 `None`)。
///
/// # Safety
/// 调用方须保证非空指针指向有效的 `AInputQueue` 并在挂接期间存活。
#[must_use]
pub unsafe fn input_queue_handle_from_raw(ptr: *mut AInputQueue) -> Option<OpaqueInputQueueHandle> {
    OpaqueInputQueueHandle::from_addr(ptr as usize)
}

/// 设置窗口缓冲几何(RGBA_8888)。
pub(crate) fn set_buffers_geometry(window: OpaqueWindowHandle, width: u32, height: u32) -> c_int {
    let ptr = window.addr() as *mut ANativeWindow;
    // SAFETY: `window` 由 `attach_window` 传入并保证在窗口打开期间有效。
    unsafe {
        ANativeWindow_setBuffersGeometry(ptr, width as i32, height as i32, WINDOW_FORMAT_RGBA_8888)
    }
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
    // SAFETY: 必须通过 AInputQueue_getEvent + finishEvent 取用与归还事件。
    while unsafe { AInputQueue_getEvent(q, &mut event) } >= 0 {
        let translated = if !event.is_null() {
            translate_event(event.cast_const(), id, map_key)
        } else {
            None
        };
        let handled = i32::from(translated.is_some());
        if let Some(native) = translated {
            out.push(native);
        }
        if !event.is_null() {
            unsafe { AInputQueue_finishEvent(q, event, handled) };
        }
        event = ptr::null_mut();
    }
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
    let win = window.addr() as *mut ANativeWindow;
    let mut buffer = ANativeWindowBuffer {
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        bits: ptr::null_mut(),
        reserved: [0; 6],
    };
    let clamped_y0 = y0.min(height);
    let clamped_y1 = y1.min(height);
    let mut dirty = ARect {
        left: 0,
        top: clamped_y0 as i32,
        right: width as i32,
        bottom: clamped_y1 as i32,
    };
    // SAFETY: `win` 有效,`buffer`/`dirty` 指向有效栈局部变量。
    let status = unsafe { ANativeWindow_lock(win, &mut buffer, &mut dirty) };
    if status != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("ANativeWindow_lock 失败({status})"),
        });
    }
    let row_bytes = (width as usize).saturating_mul(4);
    let stride_bytes = (buffer.stride.max(0) as usize).saturating_mul(4);
    let capacity = stride_bytes.saturating_mul(buffer.height.max(0) as usize);
    let target = buffer.bits.cast::<u8>();
    let copy_y0 = (dirty.top.max(0) as u32).min(height);
    let copy_y1 = (dirty.bottom.max(0) as u32).min(height);
    let required_bytes = (copy_y1 as usize).saturating_mul(stride_bytes);
    if !target.is_null() && stride_bytes >= row_bytes && required_bytes <= capacity {
        for y in copy_y0..copy_y1 {
            let source_start = (y as usize).saturating_mul(row_bytes);
            let source_end = source_start.saturating_add(row_bytes);
            if source_end > rgba.len() {
                break;
            }
            let destination = target.wrapping_add((y as usize).saturating_mul(stride_bytes));
            // SAFETY: 已校验 `stride_bytes >= row_bytes` 与 `required_bytes <= capacity`。
            unsafe {
                std::ptr::copy_nonoverlapping(
                    rgba[source_start..source_end].as_ptr(),
                    destination,
                    row_bytes,
                );
            }
        }
    }
    // SAFETY: 与 `ANativeWindow_lock` 成对调用。
    let status = unsafe { ANativeWindow_unlockAndPost(win) };
    if status != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("ANativeWindow_unlockAndPost 失败({status})"),
        });
    }
    Ok(())
}

/// 把一个 `AInputEvent` 翻译为 `Option<NativeEvent>`(未知按键返回 `None`)。
fn translate_event(
    event: *const AInputEvent,
    id: WindowId,
    map_key: fn(i32) -> Option<forma_runtime::native::NativeKey>,
) -> Option<NativeEvent> {
    if event.is_null() {
        return None;
    }
    // SAFETY: `event` 由 `AInputQueue_getEvent` 返回且未 `finishEvent`。
    unsafe {
        let event_type = AInputEvent_getType(event);
        if event_type == AINPUT_EVENT_TYPE_MOTION {
            let action = AMotionEvent_getAction(event) & AMOTION_EVENT_ACTION_MASK;
            let x = AMotionEvent_getAxisValue(event, AMOTION_EVENT_AXIS_X, 0);
            let y = AMotionEvent_getAxisValue(event, AMOTION_EVENT_AXIS_Y, 0);
            match action {
                AMOTION_EVENT_ACTION_DOWN => Some(NativeEvent::PointerPressed { id, x, y }),
                AMOTION_EVENT_ACTION_MOVE => Some(NativeEvent::PointerMoved { id, x, y }),
                AMOTION_EVENT_ACTION_UP => Some(NativeEvent::PointerReleased { id, x, y }),
                _ => None,
            }
        } else if event_type == AINPUT_EVENT_TYPE_KEY {
            let action = AKeyEvent_getAction(event);
            if action == AKEY_EVENT_ACTION_DOWN {
                let key = map_key(AKeyEvent_getKeyCode(event))?;
                let shift = AKeyEvent_getMetaState(event) & 1 != 0;
                Some(NativeEvent::KeyPressed { id, key, shift })
            } else {
                None
            }
        } else {
            None
        }
    }
}

/// `WINDOW_FORMAT_RGBA_8888`。
pub const WINDOW_FORMAT_RGBA_8888: c_int = 1;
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
/// `AMOTION_EVENT_AXIS_X`。
pub const AMOTION_EVENT_AXIS_X: c_int = 0;
/// `AMOTION_EVENT_AXIS_Y`。
pub const AMOTION_EVENT_AXIS_Y: c_int = 1;
/// `AKEY_EVENT_ACTION_DOWN`。
pub const AKEY_EVENT_ACTION_DOWN: c_int = 0;

unsafe extern "C" {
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
    /// 动作掩码后的动作(DOWN/UP/MOVE)。
    pub fn AMotionEvent_getAction(event: *const AInputEvent) -> c_int;
    /// 轴值(取 X/Y 坐标)。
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

#[cfg(test)]
mod tests {
    use super::ANativeWindowBuffer;
    use std::mem::{offset_of, size_of};

    #[test]
    fn window_lock_buffer_matches_ndk_layout() {
        let pointer = size_of::<*mut std::ffi::c_void>();
        assert_eq!(size_of::<ANativeWindowBuffer>(), 40 + pointer);
        assert_eq!(offset_of!(ANativeWindowBuffer, bits), 16);
        assert_eq!(offset_of!(ANativeWindowBuffer, reserved), 16 + pointer);
    }
}

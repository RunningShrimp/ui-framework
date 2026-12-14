//! Android NDK 绑定(M7.6 §3;ADR-008 受控 `unsafe` 集中处)。
//!
//! 刻意不引入 `jni` / `ndk` crate:只声明本后端用到的 `libandroid` 符号,
//! 与 `native-macos/ffi.rs`、`native-win32/ffi.rs` 同范式。符号由 NDK 工具链在
//! 目标平台提供;`cargo check --target aarch64-linux-android` 只做类型检查(不链接)。

#![allow(dead_code)] // 事件/呈现路径按平台逐步接入,保留完整符号面

use std::ffi::{c_int, c_void};

/// 不透明句柄:`ANativeWindow`。
pub type ANativeWindow = c_void;
/// 不透明句柄:`ALooper`。
pub type ALooper = c_void;
/// 不透明句柄:`AInputQueue`。
pub type AInputQueue = c_void;
/// 不透明句柄:`AInputEvent`。
pub type AInputEvent = c_void;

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
    /// 保留字段。
    pub reserved: [u8; 6],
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
/// `AINPUT_EVENT_FLAG_*` 之外的 `AKEY_EVENT_ACTION_DOWN`。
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
        in_out_dirty: *mut c_void,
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
    /// 轮询并分发全部就绪事件(含回调源);glue 的 cmdPollSource 靠它驱动。
    pub fn ALooper_pollAll(
        timeout_millis: c_int,
        out_fd: *mut c_int,
        out_events: *mut c_int,
        out_data: *mut *mut c_void,
    ) -> c_int;
    /// 唤醒 looper。
    pub fn ALooper_wake(looper: *mut ALooper);
    /// 把输入队列挂到 looper(IDENT_INPUT 回调里取 `AInputEvent`)。
    pub fn AInputQueue_attachLooper(
        queue: *mut AInputQueue,
        looper: *mut ALooper,
        ident: c_int,
        callback: Option<unsafe extern "C" fn(c_int, c_int, *mut c_void)>,
        data: *mut c_void,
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
    /// 窗口像素宽(setBuffersGeometry 后为配置值)。
    pub fn ANativeWindow_getWidth(window: *const ANativeWindow) -> c_int;
    /// 窗口像素高(setBuffersGeometry 后为配置值)。
    pub fn ANativeWindow_getHeight(window: *const ANativeWindow) -> c_int;
}

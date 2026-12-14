//! OHOS NativeWindow capi 绑定(全部 `unsafe` 集中于此;ADR-008 受控破例)。
//!
//! 符号与调用形态以公开参考实现核对(Taro canvas.cpp;记录见 PHASE-5-SHELL-M7.7-E3
//! §3):RequestBuffer(out 双指针 + fenceFd)/FlushBuffer(Region{null, 0})。
//! `OHNativeWindowBuffer` 结构体展开未经核实,保持**不透明类型**,不做字段访问。
//! 不引入 ndk/ohos crate:仅类型检查,链接由 OHOS NDK 工具链在运行级阶段(E4/E7)完成。

#![allow(dead_code)] // capi 常量/类型按平台表全量登记,部分暂无调用点

use std::ffi::c_void;

/// OHOS 原生窗口句柄(不透明)。
pub type OHNativeWindow = c_void;
/// OHOS 原生窗口缓冲句柄(不透明;结构体展开未核实,禁字段访问)。
pub type OHNativeWindowBuffer = c_void;
/// OHOS XComponent 句柄(不透明)。
pub type OHXComponent = c_void;

/// `OH_NativeWindow_*` 成功码(`OH_NATIVE_WINDOW_*` 返回 0 表示成功)。
pub const OH_NATIVE_WINDOW_SUCCESS: i32 = 0;
/// `OH_NativeXComponent_GetXComponentSize` 成功码。
pub const OH_NATIVEXCOMPONENT_RESULT_SUCCESS: i32 = 0;

/// OHOS 脏区描述(Rect 数组指针 + 数量)。
#[repr(C)]
pub struct Region {
    /// 脏矩形数组指针(可空 = 全帧)。
    pub rectangles: *mut Rect,
    /// 数组长度。
    pub count: u32,
}

/// OHOS 原生矩形(仅经 [`Region`] 传递,本层不自建脏区)。
#[repr(C)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

unsafe extern "C" {
    /// 通过生产者接口请求一块缓冲(out:buffer + fence)。
    pub fn OH_NativeWindow_NativeWindowRequestBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut *mut OHNativeWindowBuffer,
        fence_fd: *mut i32,
    ) -> i32;

    /// 归还缓冲并提交(Region 传 `{null, 0}` 表示无脏区,与参考实现一致)。
    pub fn OH_NativeWindow_NativeWindowFlushBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut OHNativeWindowBuffer,
        fence_fd: i32,
        region: Region,
    ) -> i32;

    /// 查询 XComponent 当前尺寸(运行级;类型级保留符号)。
    pub fn OH_NativeXComponent_GetXComponentSize(
        component: *mut OHXComponent,
        window: *mut OHNativeWindow,
        width: *mut u64,
        height: *mut u64,
    ) -> i32;
}

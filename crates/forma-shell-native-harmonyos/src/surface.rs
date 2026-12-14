//! 鸿蒙表面:实现 [`Surface`] 与 [`PresentTarget`]。
//!
//! - 事件/生命周期:ArkTS/XComponent 宿主把回调转给本层 `attach_window` / `set_focus` /
//!   `resize`;引擎每 tick 经 `take_native_events` 取走输入、`poll` 取走壳层事件。
//! - 呈现:走 OHOS NativeWindow capi(RequestBuffer → FlushBuffer,Region{null,0}
//!   与参考实现一致)。`OHNativeWindowBuffer` 结构体展开未核实 → 缓冲内容写入
//!   (stride/CPU 贴图)留运行级(E4/E7);本层完成句柄流与缓冲提交链。
//!
//! 移动与 2in1(PC)共用本 crate(验收计划 §10 :288 假设,依赖运行级验证)。

use std::collections::BTreeMap;
use std::ptr;
use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer};
use forma_layout::Size;
use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};
use forma_shell_native::NativeEvent;

use crate::ffi;
use crate::keymap::map_harmonyos_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// 一个鸿蒙原生窗口(XComponent 提供的 `OHNativeWindow` + 视口状态)。
#[derive(Debug)]
struct HarmonyosWindow {
    native_window: *mut ffi::OHNativeWindow,
    title: String,
    width: u32,
    height: u32,
    scale_factor: f32,
    focused: bool,
    open: bool,
}

/// 鸿蒙平台表面(`Surface` + `PresentTarget` 的 NativeWindow capi 实现)。
pub struct HarmonyosSurface {
    windows: BTreeMap<u64, HarmonyosWindow>,
    next_id: u64,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    size: Option<Size<f32>>,
    scale_factor: f32,
    pending_window: *mut ffi::OHNativeWindow,
}

impl std::fmt::Debug for HarmonyosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarmonyosSurface")
            .field("windows", &self.windows.len())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl HarmonyosSurface {
    /// 构造表面;`attach_window` 之后 `open`。
    #[must_use]
    pub fn new() -> Self {
        Self {
            windows: BTreeMap::new(),
            next_id: 0,
            events: Vec::new(),
            native: Vec::new(),
            size: None,
            scale_factor: 1.0,
            pending_window: ptr::null_mut(),
        }
    }

    /// 挂接 XComponent 宿主传入的 `OHNativeWindow`(在 `open` 时生效)。
    pub fn attach_window(&mut self, window: *mut ffi::OHNativeWindow) {
        self.pending_window = window;
    }

    /// 宿主把 KeyCode 交给本层:翻译并累积按键事件。
    pub fn push_key_code(&mut self, id: WindowId, key_code: i32, shift: bool) {
        let key = map_harmonyos_key(key_code);
        self.native.push(NativeEvent::KeyPressed { id, key, shift });
    }

    /// 焦点变化(宿主回调):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 视口变化(宿主 XComponent 尺寸回调):更新尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.size = Some(Size {
            width: width as f32,
            height: height as f32,
        });
        for window in self.windows.values_mut() {
            window.width = width;
            window.height = height;
        }
        if let Some((&id, _)) = self.windows.iter().next() {
            self.events.push(ShellEvent::Resized {
                id: WindowId(id),
                width,
                height,
                scale_factor: self.scale_factor,
            });
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        std::mem::take(&mut self.native)
    }

    fn window(&mut self, id: WindowId) -> Result<&mut HarmonyosWindow, FormaError> {
        self.windows
            .get_mut(&id.0)
            .ok_or(FormaError::InvalidOperation {
                reason: "鸿蒙窗口句柄未知".to_owned(),
            })
    }

    // RequestBuffer → FlushBuffer 提交链(Region{null,0},与参考实现一致)。
    fn flush_roundtrip(
        &mut self,
        native_window: *mut ffi::OHNativeWindow,
    ) -> Result<(), FormaError> {
        let mut buffer: *mut ffi::OHNativeWindowBuffer = ptr::null_mut();
        let mut fence_fd: i32 = -1;
        // SAFETY: window 为 XComponent 提供的合法句柄;out 指针均为本栈局部。
        let status = unsafe {
            ffi::OH_NativeWindow_NativeWindowRequestBuffer(
                native_window,
                &mut buffer,
                &mut fence_fd,
            )
        };
        if status != ffi::OH_NATIVE_WINDOW_SUCCESS {
            return Err(FormaError::InvalidOperation {
                reason: format!("RequestBuffer 失败({status})"),
            });
        }
        let region = ffi::Region {
            rectangles: ptr::null_mut(),
            count: 0,
        };
        // SAFETY: buffer 来自上一步 RequestBuffer 成功返回。
        let status = unsafe {
            ffi::OH_NativeWindow_NativeWindowFlushBuffer(native_window, buffer, fence_fd, region)
        };
        if status != ffi::OH_NATIVE_WINDOW_SUCCESS {
            return Err(FormaError::InvalidOperation {
                reason: format!("FlushBuffer 失败({status})"),
            });
        }
        Ok(())
    }
}

impl Default for HarmonyosSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for HarmonyosSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.pending_window.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "鸿蒙后端需先 attach_window(OHNativeWindow)".to_owned(),
            });
        }
        self.next_id += 1;
        let id = WindowId(self.next_id);
        self.size = Some(Size {
            width: spec.width as f32,
            height: spec.height as f32,
        });
        self.scale_factor = spec.scale_factor;
        self.windows.insert(
            id.0,
            HarmonyosWindow {
                native_window: self.pending_window,
                title: spec.title.clone(),
                width: spec.width,
                height: spec.height,
                scale_factor: spec.scale_factor,
                focused: true,
                open: true,
            },
        );
        self.events.push(ShellEvent::Opened { id });
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.events)
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.open = false;
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self.window(id)?;
        window.title = title.to_owned();
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self.window(id)?;
        self.events.push(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|window| Size {
            width: window.width as f32,
            height: window.height as f32,
        })
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|window| window.scale_factor)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.get(&id.0).is_some_and(|window| window.open)
    }
}

impl PresentTarget for HarmonyosSurface {
    fn size(&self) -> (u16, u16) {
        self.size
            .map_or((0, 0), |size| (size.width as u16, size.height as u16))
    }

    fn present(&mut self, _frame: &PixelBuffer) -> Result<(), FormaError> {
        // 帧内容写入需 OHNativeWindowBuffer 展开(stride/位深未核实),
        // 当前提交 RequestBuffer→FlushBuffer 链(空脏区);CPU 贴图管线留 E4/E7。
        let native_window = {
            let Some(window) = self.windows.values_mut().next() else {
                return Err(FormaError::InvalidOperation {
                    reason: "鸿蒙后端无已打开窗口".to_owned(),
                });
            };
            window.native_window
        };
        self.flush_roundtrip(native_window)
    }

    // 局部重绘暂用 trait 默认整帧回退(行区间贴图属运行级,M7.7 §7)。
}

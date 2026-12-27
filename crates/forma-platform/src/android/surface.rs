//! Android 表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。
//!
//! 关键修复(`SPEC-04-R2`):
//! - `pump_os()` 改用 `AInputQueue_getEvent` + `AInputQueue_finishEvent`,彻底消除强转 `out_data` 的 UB;
//! - `present_frame()`(`present_rows` 内部 blit 路径)传递合法 `in_out_dirty` 矩形,并严格校验 `stride_bytes >= row_bytes` 与
//!   `y1 * stride_bytes <= capacity`;
//! - 公有安全 API 使用 [`OpaqueWindowHandle`] / [`OpaqueInputQueueHandle`],零裸指针。

use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer};
use forma_layout::Size;
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    BaseWindowTable, PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent,
    Surface, WindowId, WindowSpec,
};

use crate::{OpaqueInputQueueHandle, OpaqueWindowHandle};

use crate::android::damage::rows_for_damage;
use crate::android::ffi;
use crate::android::keymap::map_android_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// `AInputQueue` 挂到 looper 时使用的 ident。
const IDENT_INPUT: i32 = 1;

/// Android 平台表面(`Surface` + `PresentTarget` 的 NDK 实现)。
pub struct AndroidSurface {
    windows: BaseWindowTable<OpaqueWindowHandle>,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    scale_factor: f32,
    looper: Option<ffi::LooperHandle>,
    queue: Option<OpaqueInputQueueHandle>,
    pending_window: Option<OpaqueWindowHandle>,
    rgba: Vec<u8>,
}

impl std::fmt::Debug for AndroidSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidSurface")
            .field("windows", &self.windows.len())
            .finish_non_exhaustive()
    }
}

impl AndroidSurface {
    /// 构造表面:取本线程 looper。`attach_window` 之后再 `open`。
    #[must_use]
    pub fn new() -> Self {
        Self {
            windows: BaseWindowTable::new(),
            events: Vec::new(),
            native: Vec::new(),
            scale_factor: 1.0,
            looper: ffi::LooperHandle::prepare(),
            queue: None,
            pending_window: None,
            rgba: Vec::new(),
        }
    }

    /// 挂接宿主提供的安全不透明 `ANativeWindow` 句柄。
    pub fn attach_window(&mut self, window: OpaqueWindowHandle) -> Result<(), FormaError> {
        self.pending_window = Some(window);
        Ok(())
    }

    /// 挂接输入队列(NativeActivity 的 `AInputQueue`);之后由 `pump_os` 安全排空。
    pub fn attach_input_queue(&mut self, queue: OpaqueInputQueueHandle) -> Result<(), FormaError> {
        self.queue = Some(queue);
        if let Some(looper) = &self.looper {
            looper.attach_input_queue(queue, IDENT_INPUT);
        }
        Ok(())
    }

    /// 把 looper 与 `AInputQueue` 中累积的输入事件安全翻译进 `native`。
    pub fn pump_os(&mut self) {
        let Some(looper) = &self.looper else {
            return;
        };
        loop {
            let ident = looper.poll_once();
            if ident < 0 {
                break;
            }
            if ident == IDENT_INPUT
                && let Some(queue) = self.queue
            {
                let Some(id) = self.windows.first_id() else {
                    continue;
                };
                ffi::drain_input_queue(queue, id, map_android_key, &mut self.native);
            }
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        std::mem::take(&mut self.native)
    }

    /// 焦点变化:更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(id) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 窗口几何变化:更新视口并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        let mut first_id = None;
        for (id, window) in self.windows.iter_mut() {
            if first_id.is_none() {
                first_id = Some(id);
            }
            window.width = width;
            window.height = height;
            let _ = ffi::set_buffers_geometry(window.handle, width, height);
        }
        if let Some(id) = first_id {
            self.events.push(ShellEvent::Resized {
                id,
                width,
                height,
                scale_factor: self.scale_factor,
            });
        }
    }

    fn present_rows(
        &mut self,
        window: WindowId,
        frame: &PixelBuffer,
        y0: u32,
        y1: u32,
    ) -> Result<(), FormaError> {
        let Some(target) = self.windows.get(window).filter(|w| w.open) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("Android 窗口 {window:?} 未打开或已关闭"),
            });
        };
        let handle = target.handle;
        self.rgba.clear();
        self.rgba.reserve(frame.rgba.len());
        for px in frame.rgba.as_chunks::<4>().0 {
            self.rgba.extend_from_slice(&[px[0], px[1], px[2], 0xFF]);
        }
        ffi::blit_rows(handle, &self.rgba, frame.width, frame.height, y0, y1)
    }
}

impl Default for AndroidSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for AndroidSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let Some(window) = self.pending_window.take() else {
            return Err(FormaError::InvalidOperation {
                reason: "Android 后端需先 attach_window(OpaqueWindowHandle)".to_owned(),
            });
        };
        let status = ffi::set_buffers_geometry(window, spec.width, spec.height);
        if status != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("ANativeWindow_setBuffersGeometry 失败({status})"),
            });
        }
        self.scale_factor = spec.scale_factor;
        let id = self.windows.insert(
            window,
            spec.title.clone(),
            spec.width,
            spec.height,
            spec.scale_factor,
            true,
        );
        self.events.push(ShellEvent::Opened { id });
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.events)
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(id) {
            window.open = false;
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self
            .windows
            .get_mut(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Android 窗口句柄未知".to_owned(),
            })?;
        window.title = title.to_owned();
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self
            .windows
            .get(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Android 窗口句柄未知".to_owned(),
            })?;
        if let Some(looper) = &self.looper {
            looper.wake();
        }
        self.events.push(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.size(id)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.scale_factor(id)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.is_open(id)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::PRESENT_PIXELS
    }
}

impl PresentTarget for AndroidSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.windows.size(window)
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { .. } => {
                return Err(FormaError::CapabilityDenied {
                    extension: "platform.android".to_owned(),
                    reason: "AndroidSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        if damage.is_empty() {
            self.present_rows(window, &pixels, 0, pixels.height)?;
            return Ok(PresentOutcome::PresentedFull);
        }
        match rows_for_damage(&damage, pixels.height) {
            Some((y0, y1)) => {
                self.present_rows(window, &pixels, y0, y1)?;
                Ok(PresentOutcome::PresentedPartial {
                    rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                })
            }
            None => Ok(PresentOutcome::SkippedStatic),
        }
    }
}

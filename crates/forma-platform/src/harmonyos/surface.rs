//! 鸿蒙表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。

use std::time::Duration;

use forma_kernel::FormaError;
use forma_layout::Size;
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Surface,
    WindowId, WindowSpec,
};

use crate::OpaqueWindowHandle;
use crate::common::surface_core::SurfaceCore;

use crate::harmonyos::ffi;
use crate::harmonyos::framebuffer::HarmonyFormFactor;
use crate::harmonyos::keymap::map_harmonyos_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
/// 等待 `RequestBuffer` 同步栅栏的超时上限(毫秒),避免异常合成器卡死主线程。
const FENCE_WAIT_TIMEOUT_MS: i32 = 1_000;

/// 鸿蒙平台表面(`Surface` + `PresentTarget` 的 NativeWindow capi 实现)。
pub struct HarmonyosSurface {
    core: SurfaceCore<OpaqueWindowHandle>,
    pending_window: Option<OpaqueWindowHandle>,
    form_factor: HarmonyFormFactor,
}

impl std::fmt::Debug for HarmonyosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarmonyosSurface")
            .field("windows", &self.core.len())
            .field("form_factor", &self.form_factor)
            .finish_non_exhaustive()
    }
}

impl HarmonyosSurface {
    /// 构造表面(默认 `Mobile` 形态);`attach_window` 之后 `open`。
    #[must_use]
    pub fn new() -> Self {
        Self::with_form_factor(HarmonyFormFactor::Mobile)
    }

    /// 以指定设备形态(`Mobile` 或 `Pc2In1`)构造表面。
    #[must_use]
    pub fn with_form_factor(form_factor: HarmonyFormFactor) -> Self {
        Self {
            core: SurfaceCore::new(),
            pending_window: None,
            form_factor,
        }
    }

    /// 返回当前设备形态。
    #[must_use]
    pub const fn form_factor(&self) -> HarmonyFormFactor {
        self.form_factor
    }

    /// 挂接 XComponent 宿主传入的安全不透明 `OHNativeWindow` 句柄。
    pub fn attach_window(&mut self, window: OpaqueWindowHandle) -> Result<(), FormaError> {
        self.pending_window = Some(window);
        Ok(())
    }

    /// 宿主投递 KeyCode:未知键返回 `None` 并安全忽略(严禁误发 `Escape`)。
    pub fn push_key_code(&mut self, id: WindowId, key_code: i32, shift: bool) {
        if let Some(key) = map_harmonyos_key(key_code) {
            self.core
                .push_native(NativeEvent::KeyPressed { id, key, shift });
        }
    }

    /// 宿主投递触控/指针按下事件。
    pub fn push_touch_down(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递触控/指针移动或悬停事件。
    pub fn push_pointer_moved(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递触控/指针抬起事件。
    pub fn push_touch_up(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerReleased { id, x, y });
    }

    /// 宿主投递滚轮事件(`Pc2In1` 键鼠滚动)。
    pub fn push_wheel(&mut self, id: WindowId, x: f32, y: f32, delta_y: f32) {
        self.core
            .push_native(NativeEvent::Wheel { id, x, y, delta_y });
    }

    /// 焦点变化(宿主回调):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 视口变化(宿主 XComponent 尺寸回调):更新尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.core.resize_all(width, height, |_| {});
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }
}

impl Default for HarmonyosSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for HarmonyosSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let Some(pending) = self.pending_window.take() else {
            return Err(FormaError::InvalidOperation {
                reason: "鸿蒙后端需先 attach_window(OpaqueWindowHandle)".to_owned(),
            });
        };
        Ok(self.core.insert_window(pending, spec, true))
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self.core.close_window(id);
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "鸿蒙")?;
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "鸿蒙")
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.core.size(id)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.core.scale_factor(id)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.core.is_open(id)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        self.form_factor.capabilities()
    }
}

impl PresentTarget for HarmonyosSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let pixels = match frame {
            PresentFrame::CpuPixels { pixels, .. } => pixels,
            PresentFrame::SceneDirect { .. } => {
                return Err(FormaError::CapabilityDenied {
                    extension: "platform.harmonyos".to_owned(),
                    reason: "HarmonyosSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        let native_window = self.core.open_handle(window, "鸿蒙")?;
        ffi::flush_frame(native_window, &pixels, FENCE_WAIT_TIMEOUT_MS)?;
        Ok(PresentOutcome::PresentedFull)
    }
}

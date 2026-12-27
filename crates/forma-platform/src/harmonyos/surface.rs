//! 鸿蒙表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。

use std::time::Duration;

use forma_kernel::FormaError;
use forma_layout::Size;
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    BaseWindowTable, PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent,
    Surface, WindowId, WindowSpec,
};

use crate::OpaqueWindowHandle;

use crate::harmonyos::ffi;
use crate::harmonyos::framebuffer::HarmonyFormFactor;
use crate::harmonyos::keymap::map_harmonyos_key;
use crate::harmonyos::stage::{
    HarmonyAccessibilityBridge, HarmonyAvoidArea, HarmonyImeBridge, HarmonySafeInsets,
    HarmonySurfaceHolder,
};

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
/// 等待 `RequestBuffer` 同步栅栏的超时上限(毫秒),避免异常合成器卡死主线程。
const FENCE_WAIT_TIMEOUT_MS: i32 = 1_000;

/// 鸿蒙平台表面(`Surface` + `PresentTarget` 的 NativeWindow capi 实现)。
pub struct HarmonyosSurface {
    windows: BaseWindowTable<OpaqueWindowHandle>,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    scale_factor: f32,
    pending_window: Option<OpaqueWindowHandle>,
    form_factor: HarmonyFormFactor,
    holder: HarmonySurfaceHolder,
    avoid_area: HarmonyAvoidArea,
    ime: HarmonyImeBridge,
    ax: HarmonyAccessibilityBridge,
}

impl std::fmt::Debug for HarmonyosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarmonyosSurface")
            .field("windows", &self.windows.len())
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
            windows: BaseWindowTable::new(),
            events: Vec::new(),
            native: Vec::new(),
            scale_factor: 1.0,
            pending_window: None,
            form_factor,
            holder: HarmonySurfaceHolder::new(),
            avoid_area: HarmonyAvoidArea::default(),
            ime: HarmonyImeBridge::new(),
            ax: HarmonyAccessibilityBridge::new(),
        }
    }

    /// 返回 SurfaceHolder 生命周期状态机可变引用。
    pub fn surface_holder_mut(&mut self) -> &mut HarmonySurfaceHolder {
        &mut self.holder
    }

    /// 更新当前窗口避让区快照。
    pub fn set_avoid_area(&mut self, avoid_area: HarmonyAvoidArea) {
        self.avoid_area = avoid_area;
    }

    /// 返回按当前形态合并后的安全区内边距。
    #[must_use]
    pub fn safe_insets(&self) -> HarmonySafeInsets {
        self.avoid_area.resolved_insets(self.form_factor)
    }

    /// 返回输入法桥可变引用。
    pub fn ime_mut(&mut self) -> &mut HarmonyImeBridge {
        &mut self.ime
    }

    /// 返回无障碍 v3 桥可变引用。
    pub fn ax_bridge_mut(&mut self) -> &mut HarmonyAccessibilityBridge {
        &mut self.ax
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
            self.native.push(NativeEvent::KeyPressed { id, key, shift });
        }
    }

    /// 宿主投递触控/指针按下事件。
    pub fn push_touch_down(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递触控/指针移动或悬停事件。
    pub fn push_pointer_moved(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递触控/指针抬起事件。
    pub fn push_touch_up(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerReleased { id, x, y });
    }

    /// 宿主投递滚轮事件(`Pc2In1` 键鼠滚动)。
    pub fn push_wheel(&mut self, id: WindowId, x: f32, y: f32, delta_y: f32) {
        self.native.push(NativeEvent::Wheel { id, x, y, delta_y });
    }

    /// 焦点变化(宿主回调):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(id) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 视口变化(宿主 XComponent 尺寸回调):更新尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        let mut first_id = None;
        for (id, window) in self.windows.iter_mut() {
            if first_id.is_none() {
                first_id = Some(id);
            }
            window.width = width;
            window.height = height;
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

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        std::mem::take(&mut self.native)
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
        self.scale_factor = spec.scale_factor;
        let id = self.windows.insert(
            pending,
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
                reason: "鸿蒙窗口句柄未知".to_owned(),
            })?;
        window.title = title.to_owned();
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self
            .windows
            .get(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "鸿蒙窗口句柄未知".to_owned(),
            })?;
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
        self.form_factor.capabilities()
    }
}

impl PresentTarget for HarmonyosSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.windows.size(window)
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
        let native_window = self
            .windows
            .get(window)
            .filter(|w| w.open)
            .map(|w| w.handle)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("鸿蒙窗口 {window:?} 未打开或已关闭"),
            })?;
        ffi::flush_frame(native_window, &pixels, FENCE_WAIT_TIMEOUT_MS)?;
        Ok(PresentOutcome::PresentedFull)
    }
}

//! 鸿蒙表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。
//!
//! 通过 [`HarmonySurfaceAdapter`] 驱动 `OH_ArkUI_SurfaceHolder` 生命周期、避让区与
//! `VK_OHOS_SURFACE` GPU 直通(不可用时自动回退 `OH_NativeWindow` CPU 拷贝,`SPEC-V3-03-R1`)。

use std::time::Duration;

use forma_kernel::FormaError;
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    PlatformCapabilities, PresentDecision, PresentFrame, PresentOutcome, PresentTarget, ShellEvent,
    Size, Surface, WindowId, WindowSpec,
};

use crate::OpaqueWindowHandle;
use crate::common::surface_core::SurfaceCore;

use crate::harmonyos::desktop_2in1::ImmersiveTitlebarChain;
use crate::harmonyos::ffi;
use crate::harmonyos::framebuffer::HarmonyFormFactor;
use crate::harmonyos::ime_a11y::OhosA11yInput;
use crate::harmonyos::keymap::map_harmonyos_key;
use crate::harmonyos::stage::{
    HarmonyAvoidAreaType, HarmonySafeInsets, HarmonySurfaceAdapter, OhosPresentPath,
};

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
/// 等待 `RequestBuffer` 同步栅栏的超时上限(毫秒),避免异常合成器卡死主线程。
const FENCE_WAIT_TIMEOUT_MS: i32 = 1_000;

/// 鸿蒙平台表面(`Surface` + `PresentTarget` 的 ArkUI SurfaceHolder / NativeWindow 实现)。
pub struct HarmonyosSurface {
    core: SurfaceCore<OpaqueWindowHandle>,
    pending_window: Option<OpaqueWindowHandle>,
    form_factor: HarmonyFormFactor,
    adapter: HarmonySurfaceAdapter,
}

impl std::fmt::Debug for HarmonyosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarmonyosSurface")
            .field("windows", &self.core.len())
            .field("form_factor", &self.form_factor)
            .field("present_path", &self.adapter.active_present_path())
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
            adapter: HarmonySurfaceAdapter::new(),
        }
    }

    /// 返回当前设备形态。
    #[must_use]
    pub const fn form_factor(&self) -> HarmonyFormFactor {
        self.form_factor
    }

    /// 返回内部表面适配器(生命周期状态机与避让区)。
    #[must_use]
    pub const fn adapter(&self) -> &HarmonySurfaceAdapter {
        &self.adapter
    }

    /// 返回当前激活的呈现路径(`VulkanDirect` 或回退 `NativeWindowCpu`)。
    #[must_use]
    pub const fn present_path(&self) -> Option<OhosPresentPath> {
        self.adapter.active_present_path()
    }

    /// 更新 `Window.AvoidArea` 实时避让内边距。
    ///
    /// # Errors
    /// 内边距非法时返回 [`FormaError::InvalidOperation`]。
    pub fn set_avoid_area(
        &mut self,
        area_type: HarmonyAvoidAreaType,
        insets: HarmonySafeInsets,
    ) -> Result<(), FormaError> {
        self.adapter.avoid_area_mut().set_area(area_type, insets)
    }

    /// 将完成的 PC `2in1` 5 步沉浸式标题栏链应用到表面避让区。
    ///
    /// # Errors
    /// 配置链未完成时返回 [`FormaError::InvalidOperation`]。
    pub fn apply_titlebar_chain(
        &mut self,
        chain: &ImmersiveTitlebarChain,
    ) -> Result<(), FormaError> {
        chain.apply_to_avoid_area(self.adapter.avoid_area_mut())
    }

    /// 挂接 `OH_ArkUI_SurfaceHolder` 宿主传入的安全不透明 `OHNativeWindow` 句柄。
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

    /// 焦点变化(宿主回调):仅推 `FocusChanged`,不隐藏表面(确保 PC `2in1` 失焦窗口仍可正常渲染)。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 表面进入可见态(对应 `OnSurfaceShow`):允许后续帧提交。
    ///
    /// # Errors
    /// 状态机尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_shown(&mut self) -> Result<(), FormaError> {
        self.adapter.on_surface_shown()
    }

    /// 表面进入隐藏态(对应 `OnSurfaceHide`):暂停后续帧提交。
    ///
    /// # Errors
    /// 状态机尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_hidden(&mut self) -> Result<(), FormaError> {
        self.adapter.on_surface_hidden()
    }

    /// 将来自 `OH_ArkUI_AccessibilityProvider` 的反向动作码映射为安全输入 DTO。
    ///
    /// # Errors
    /// 未知动作码或 `SET_TEXT` 缺失文本参数时返回 [`FormaError::InvalidOperation`]。
    pub fn map_a11y_action(
        &self,
        element_id: i64,
        action_code: u32,
        text_arg: Option<String>,
    ) -> Result<OhosA11yInput, FormaError> {
        ffi::dispatch_a11y_action_from_capi(element_id, action_code, text_arg)
    }

    /// 视口变化(宿主 SurfaceHolder 尺寸回调):更新状态机尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        let _ = self.adapter.on_surface_resized(width, height);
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
        let _ = self.adapter.on_surface_created_with_probe(
            spec.width,
            spec.height,
            pending.addr() as u64,
            ffi::probe_vulkan_ohos_surface,
        )?;
        self.adapter.on_surface_shown()?;
        Ok(self.core.insert_window(pending, spec, true))
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if self.core.close_window_checked(id, "鸿蒙")?.is_some() {
            self.adapter.on_surface_destroyed();
        }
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
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { .. } => {
                return Err(FormaError::CapabilityDenied {
                    extension: "platform.harmonyos".to_owned(),
                    reason: "HarmonyosSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        let decision = self
            .adapter
            .plan_present((pixels.width, pixels.height), &damage);
        if decision == PresentDecision::Skip {
            return Ok(PresentOutcome::SkippedStatic);
        }
        let native_window = self.core.open_handle(window, "鸿蒙")?;
        if self.adapter.active_present_path() == Some(OhosPresentPath::VulkanDirect)
            && let Err(err) = ffi::probe_vulkan_ohos_surface(native_window.addr() as u64)
        {
            self.adapter.fallback_to_cpu(err.to_string());
        }
        // `ffi::flush_frame` 当前提交 `Region { rectangles: null, rect_number: 0 }`(全帧),
        // 故须如实上报 `PresentedFull`,直至局部脏区矩形直通 NativeWindow。
        ffi::flush_frame(native_window, &pixels, FENCE_WAIT_TIMEOUT_MS)?;
        Ok(PresentOutcome::PresentedFull)
    }
}

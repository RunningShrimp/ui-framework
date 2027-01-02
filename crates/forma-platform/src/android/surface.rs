//! Android 表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。
//!
//! 关键修复(`SPEC-04-R2`):
//! - `pump_os()` 改用 `AInputQueue_getEvent` + `AInputQueue_finishEvent`,彻底消除强转 `out_data` 的 UB;
//! - `present_frame()`(`present_rows` 内部 blit 路径)传递合法 `in_out_dirty` 矩形,并严格校验 `stride_bytes >= row_bytes` 与
//!   `y1 * stride_bytes <= capacity`;
//! - 公有安全 API 使用 [`OpaqueWindowHandle`] / [`OpaqueInputQueueHandle`],零裸指针。

#[cfg(all(target_os = "android", feature = "gpu"))]
use std::collections::BTreeMap;
#[cfg(all(target_os = "android", feature = "gpu"))]
use std::sync::Arc;
use std::time::Duration;

use forma_kernel::{AccessKitTreeUpdate, FormaError, NodeId, PixelBuffer};
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    AxAction, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget,
    ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::common::blit::convert_rgba_opaque;
use crate::common::surface_core::SurfaceCore;
use crate::{OpaqueInputQueueHandle, OpaqueWindowHandle};

use crate::android::damage::rows_for_damage;
use crate::android::ffi;
use crate::android::keymap::map_android_key;
use crate::android::lifecycle::{
    AndroidAxElement, AndroidBridgeState, AndroidEnvironmentEvent, AndroidSafeInsets,
};

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// `AInputQueue` 挂到 looper 时使用的 ident(避开 `LOOPER_ID_MAIN = 1`)。
const IDENT_INPUT: i32 = 2;

/// Android 平台表面(`Surface` + `PresentTarget` 的 NDK 实现)。
///
/// 字段声明顺序具有安全性含义:`gpu_backends` 须排在 `core` 与 `pending_window` 之前,
/// 确保析构时先释放 `wgpu::Surface` 再释放底层 `ANativeWindow`。
pub struct AndroidSurface {
    #[cfg(all(target_os = "android", feature = "gpu"))]
    gpu_backends: BTreeMap<u64, (forma_render::GpuWindowBackend, (u16, u16))>,
    #[cfg(all(target_os = "android", feature = "gpu"))]
    gpu_fallback_cpu: bool,
    #[cfg(all(target_os = "android", feature = "gpu"))]
    consecutive_gpu_failures: u8,
    #[cfg(all(target_os = "android", feature = "gpu"))]
    registered_fonts: BTreeMap<u64, Arc<[u8]>>,
    core: SurfaceCore<OpaqueWindowHandle>,
    looper: Option<ffi::LooperHandle>,
    queue: Option<OpaqueInputQueueHandle>,
    pending_window: Option<OpaqueWindowHandle>,
    rgba: Vec<u8>,
    bridge: AndroidBridgeState,
    drag_tracker: crate::common::drag_drop::DragDropTracker,
    permission_bridge: crate::common::stub::BridgeSlot<dyn crate::shell::OsPermissionBridge>,
    pending_shell_events: std::collections::VecDeque<crate::shell::ShellEvent>,
}

impl std::fmt::Debug for AndroidSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidSurface")
            .field("windows", &self.core.len())
            .finish_non_exhaustive()
    }
}

impl AndroidSurface {
    /// 构造表面:取本线程 looper。`attach_window` 之后再 `open`。
    #[must_use]
    pub fn new() -> Self {
        crate::install_system_locale_provider();
        Self {
            #[cfg(all(target_os = "android", feature = "gpu"))]
            gpu_backends: BTreeMap::new(),
            #[cfg(all(target_os = "android", feature = "gpu"))]
            gpu_fallback_cpu: false,
            #[cfg(all(target_os = "android", feature = "gpu"))]
            consecutive_gpu_failures: 0,
            #[cfg(all(target_os = "android", feature = "gpu"))]
            registered_fonts: BTreeMap::new(),
            core: SurfaceCore::new(),
            looper: ffi::LooperHandle::prepare(),
            queue: None,
            pending_window: None,
            rgba: Vec::new(),
            bridge: AndroidBridgeState::new(),
            drag_tracker: crate::common::drag_drop::DragDropTracker::new(),
            permission_bridge: crate::common::stub::BridgeSlot::default(),
            pending_shell_events: std::collections::VecDeque::new(),
        }
    }

    /// Install or clear an optional JNI/host permission callback bridge (`SPEC-V6-04-R6`).
    pub fn set_permission_bridge(
        &mut self,
        bridge: Option<std::sync::Arc<dyn crate::shell::OsPermissionBridge>>,
    ) {
        self.permission_bridge.set(bridge);
    }

    /// Install or clear an optional JNI/host `ClipboardManager` + `startDragAndDrop` bridge.
    pub fn set_clipboard_bridge(
        &mut self,
        bridge: Option<std::sync::Arc<dyn crate::android::AndroidClipboardBridge>>,
    ) {
        self.bridge.set_clipboard_bridge(bridge);
    }

    /// 读取 Android 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
    ///
    /// # Errors
    /// 未挂接桥或权限/焦点不可用时返回 [`FormaError::CapabilityDenied`]。
    pub fn read_clipboard_payload(&self) -> Result<forma_kernel::ClipboardPayload, FormaError> {
        self.bridge.read_clipboard_payload()
    }

    /// 写入 Android 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
    ///
    /// # Errors
    /// 载荷非法返回 [`FormaError::InvalidOperation`]；未挂接桥返回 [`FormaError::CapabilityDenied`]。
    pub fn write_clipboard_payload(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        self.bridge.write_clipboard_payload(payload)
    }

    /// 发起 Android 拖放（未挂接桥时诚实返回 `CapabilityDenied`）。
    ///
    /// # Errors
    /// 载荷非法返回 [`FormaError::InvalidOperation`]；未挂接桥返回 [`FormaError::CapabilityDenied`]。
    pub fn start_drag_drop(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        self.bridge.start_drag_drop(payload)
    }

    /// 供未来 Kotlin/JNI 宿主桥投递校验后的跨应用拖放事件。
    ///
    /// # Errors
    /// 事件坐标非有限或载荷非法时返回 [`FormaError::InvalidOperation`]。
    pub fn push_drag_drop_event(
        &mut self,
        event: forma_kernel::DragDropEvent,
    ) -> Result<(), FormaError> {
        self.drag_tracker.push(event)
    }

    /// 排空待消费跨应用拖放事件。
    pub fn drain_drag_drop_events(&mut self) -> Vec<forma_kernel::DragDropEvent> {
        self.drag_tracker.drain()
    }

    /// 挂接宿主提供的安全不透明 `ANativeWindow` 句柄(获取引用计数的独占持有权)。
    pub fn attach_window(&mut self, window: OpaqueWindowHandle) -> Result<(), FormaError> {
        ffi::acquire_window(window);
        if let Some(prev) = self.pending_window.replace(window) {
            ffi::release_window(prev);
        }
        Ok(())
    }

    fn detach_input_queue(&mut self) {
        if let Some(queue) = self.queue.take()
            && self.looper.is_some()
        {
            ffi::LooperHandle::detach_input_queue(queue);
        }
    }

    /// 挂接输入队列(NativeActivity 的 `AInputQueue`);重绑前先分离旧队列。
    pub fn attach_input_queue(&mut self, queue: OpaqueInputQueueHandle) -> Result<(), FormaError> {
        self.detach_input_queue();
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
                let Some(id) = self.core.first_id() else {
                    continue;
                };
                ffi::drain_input_queue(queue, id, map_android_key, self.core.native_mut());
            }
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    /// 焦点变化:更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 窗口几何变化:清理旧 GPU swapchain,更新视口并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        #[cfg(all(target_os = "android", feature = "gpu"))]
        self.gpu_backends.clear();
        self.core.resize_all(width, height, |handle| {
            let _ = ffi::set_buffers_geometry(*handle, width, height);
        });
    }

    /// JNI 触控输入(`0=down, 1=move, 2=up, 3=cancel→released`),拒绝非有限坐标与未知 `kind`。
    pub fn push_touch_event(&mut self, id: WindowId, kind: u8, x: f32, y: f32) {
        if let Some(event) = AndroidBridgeState::translate_touch(id, kind, x, y) {
            self.core.push_native(event);
        }
    }

    /// JNI 按键输入(经 [`map_android_key`] 映射,未知按键忽略)。
    pub fn push_key_event(&mut self, id: WindowId, keycode: i32, shift: bool, pressed: bool) {
        if let Some(event) = AndroidBridgeState::translate_key(id, keycode, shift, pressed) {
            self.core.push_native(event);
        }
    }

    /// JNI 输入法提交最终文本。
    pub fn push_text_input(&mut self, text: impl Into<String>) {
        self.bridge.push_text_input(text);
    }

    /// JNI 输入法开始组合。
    pub fn push_composition_began(&mut self) {
        self.bridge.push_composition_began();
    }

    /// JNI 输入法更新预编辑文本。
    pub fn push_composition_updated(&mut self, text: impl Into<String>) {
        self.bridge.push_composition_updated(text);
    }

    /// JNI 输入法结束组合并提交最终文本。
    pub fn push_composition_ended(&mut self, text: impl Into<String>) {
        self.bridge.push_composition_ended(text);
    }

    /// JNI 输入法取消组合。
    pub fn push_composition_cancelled(&mut self) {
        self.bridge.push_composition_cancelled();
    }

    /// 排空有界 IME 事件队列(FIFO,上限 256)。
    #[must_use]
    pub fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        self.bridge.take_ime_events()
    }

    /// 记录一次 Android 预测性返回(`OnBackInvokedCallback`)触发(饱和计数)。
    pub fn push_back_invoked(&mut self) {
        self.bridge.push_back_invoked();
    }

    /// 取出并清零累计预测性返回触发次数。
    #[must_use]
    pub fn take_back_invoked_count(&mut self) -> u32 {
        self.bridge.take_back_invoked_count()
    }

    /// 更新系统栏 / 刘海 / 输入法安全区(忽略负数与非有限值)。
    pub fn set_safe_area(&mut self, insets: AndroidSafeInsets) {
        self.bridge.set_safe_area(insets);
    }

    /// 读取最近一次合法安全区插值。
    #[must_use]
    pub const fn safe_area(&self) -> AndroidSafeInsets {
        self.bridge.safe_area()
    }

    /// 更新折叠屏姿态与铰链矩形。
    ///
    /// # Errors
    /// 若 `hinge_rect` 非有限或宽/高为负，则返回 [`FormaError::InvalidOperation`]。
    pub fn set_fold_posture(
        &mut self,
        posture: forma_kernel::FoldPosture,
    ) -> Result<(), FormaError> {
        self.bridge.set_fold_posture(posture)
    }

    /// 读取最近一次合法折叠屏姿态。
    #[must_use]
    pub const fn fold_posture(&self) -> forma_kernel::FoldPosture {
        self.bridge.fold_posture()
    }

    /// 推入一条环境偏好 / Material You 动态强调色事件(有界 FIFO,上限 256)。
    pub fn push_environment_event(&mut self, event: AndroidEnvironmentEvent) {
        self.bridge.push_environment_event(event);
    }

    /// 排空有界环境偏好事件队列。
    #[must_use]
    pub fn take_environment_events(&mut self) -> Vec<AndroidEnvironmentEvent> {
        self.bridge.take_environment_events()
    }

    /// 增量应用 AccessKit v3 语义更新(供 TalkBack 虚拟节点表读取)。
    pub fn apply_accesskit(&mut self, update: &AccessKitTreeUpdate) {
        self.bridge.apply_accesskit(update);
    }

    /// 返回当前 TalkBack 无障碍节点快照。
    #[must_use]
    pub fn accessibility_elements(&self) -> Vec<AndroidAxElement> {
        self.bridge.accessibility_elements()
    }

    /// 返回当前无障碍焦点节点 ID。
    #[must_use]
    pub const fn accessibility_focus(&self) -> Option<u64> {
        self.bridge.accessibility_focus()
    }

    /// 推入一条 TalkBack 反向语义动作(有界 FIFO,上限 256)。
    pub fn push_semantic_action(&mut self, node_id: u64, action: AxAction) {
        self.bridge.push_semantic_action(node_id, action);
    }

    /// 排空已过滤存活节点的 TalkBack 反向语义动作队列。
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        self.bridge.take_semantic_actions()
    }

    fn present_rows(
        &mut self,
        window: WindowId,
        frame: &PixelBuffer,
        y0: u32,
        y1: u32,
    ) -> Result<(), FormaError> {
        let handle = self.core.open_handle(window, "Android")?;
        convert_rgba_opaque(&frame.rgba, &mut self.rgba);
        ffi::blit_rows(handle, &self.rgba, frame.width, frame.height, y0, y1)
    }
}

impl Drop for AndroidSurface {
    fn drop(&mut self) {
        // 先析构 GPU 后端,确保 `wgpu::Surface` 在 `ANativeWindow_release` 之前释放。
        #[cfg(all(target_os = "android", feature = "gpu"))]
        self.gpu_backends.clear();
        self.detach_input_queue();
        if let Some(pending) = self.pending_window.take() {
            ffi::release_window(pending);
        }
        for (_, entry) in self.core.iter_mut() {
            if entry.open {
                entry.open = false;
                ffi::release_window(entry.handle);
            }
        }
    }
}

impl Default for AndroidSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::shell::OsShell for AndroidSurface {
    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        crate::shell::query_permission_via_bridge(
            self.permission_bridge.as_deref(),
            "Android",
            kind,
        )
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        crate::shell::request_permission_via_bridge(
            self.permission_bridge.as_deref(),
            "Android",
            kind,
        )
    }

    /// Forwarded from `Activity.onNewIntent` / `getIntent().getDataString()`.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        self.pending_shell_events.drain(..).collect()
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
            ffi::release_window(window);
            return Err(FormaError::InvalidOperation {
                reason: format!("ANativeWindow_setBuffersGeometry 失败({status})"),
            });
        }
        Ok(self.core.insert_window(window, spec, true))
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        // 先移除对应 GPU 后端,确保 `wgpu::Surface` 在 `ANativeWindow_release` 之前释放。
        #[cfg(all(target_os = "android", feature = "gpu"))]
        self.gpu_backends.remove(&id.0);
        if let Some(window) = self.core.close_window_checked(id, "Android")? {
            ffi::release_window(window.handle);
            let any_open = self.core.iter_mut().any(|(_, w)| w.open);
            if !any_open {
                self.detach_input_queue();
            }
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "Android")?;
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "Android")?;
        if let Some(looper) = &self.looper {
            looper.wake();
        }
        Ok(())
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
        let base = PlatformCapabilities::PRESENT_PIXELS
            | PlatformCapabilities::SAFE_AREA
            | PlatformCapabilities::IME
            | PlatformCapabilities::CLIPBOARD;
        if cfg!(all(target_os = "android", feature = "gpu")) {
            base | PlatformCapabilities::GPU_SURFACE
        } else {
            base
        }
    }
}

impl PresentTarget for AndroidSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
    }

    #[cfg(all(target_os = "android", feature = "gpu"))]
    fn supports_scene_direct(&self) -> bool {
        crate::common::scene_direct_supported(
            self.core.first_id().is_some_and(|id| self.core.is_open(id)),
            self.gpu_fallback_cpu,
        )
    }

    #[cfg(all(target_os = "android", feature = "gpu"))]
    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        if font_id == 0 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("font_id must be non-zero"),
            });
        }
        for (backend, _) in self.gpu_backends.values_mut() {
            backend.register_font_bytes(font_id, Arc::clone(&bytes))?;
        }
        self.registered_fonts.insert(font_id, bytes);
        Ok(())
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect {
                scene,
                damage,
                viewport,
                scale_factor,
            } => {
                #[cfg(all(target_os = "android", feature = "gpu"))]
                {
                    let (handle, width, height) = {
                        let target = self
                            .core
                            .get(window)
                            .filter(|w| w.open && w.handle.addr() != 0)
                            .ok_or_else(|| FormaError::CapabilityDenied {
                                extension: String::from("render-gpu-window"),
                                reason: String::from("window has no live ANativeWindow"),
                            })?;
                        let eff_scale = if scale_factor.is_finite() && scale_factor > 0.0 {
                            scale_factor
                        } else if target.scale_factor.is_finite() && target.scale_factor > 0.0 {
                            target.scale_factor
                        } else {
                            1.0
                        };
                        let vw = if viewport.width.is_finite() && viewport.width > 0.0 {
                            viewport.width
                        } else {
                            target.width as f32
                        };
                        let vh = if viewport.height.is_finite() && viewport.height > 0.0 {
                            viewport.height
                        } else {
                            target.height as f32
                        };
                        let pw = (vw * eff_scale).round().clamp(0.0, f32::from(u16::MAX)) as u16;
                        let ph = (vh * eff_scale).round().clamp(0.0, f32::from(u16::MAX)) as u16;
                        if pw == 0 || ph == 0 {
                            return Err(FormaError::CapabilityDenied {
                                extension: String::from("render-gpu-window"),
                                reason: String::from("SceneDirect surface size must be non-zero"),
                            });
                        }
                        (target.handle, pw, ph)
                    };
                    if self.gpu_fallback_cpu {
                        return Err(FormaError::CapabilityDenied {
                            extension: String::from("render-gpu-window"),
                            reason: String::from("Android GPU recovery exhausted; fallback to CPU"),
                        });
                    }
                    if !self.gpu_backends.contains_key(&window.0) {
                        let mut backend = match ffi::attach_gpu_window(handle, width, height) {
                            Ok(backend) => backend,
                            Err(err) => {
                                crate::common::record_gpu_surface_failure(
                                    &mut self.consecutive_gpu_failures,
                                    &mut self.gpu_fallback_cpu,
                                    false,
                                );
                                return Err(err);
                            }
                        };
                        for (&font_id, bytes) in &self.registered_fonts {
                            backend.register_font_bytes(font_id, Arc::clone(bytes))?;
                        }
                        self.gpu_backends
                            .insert(window.0, (backend, (width, height)));
                    }
                    let (result, exhausted) = if let Some((backend, stored_size)) =
                        self.gpu_backends.get_mut(&window.0)
                    {
                        if *stored_size != (width, height) {
                            backend.resize(width, height);
                            *stored_size = (width, height);
                        }
                        let res = if damage.is_empty() {
                            backend.present_frame(&scene).map(|_| ())
                        } else {
                            backend.present_frame_damaged(&scene, &damage).map(|_| ())
                        };
                        let exhausted = backend.device_recovery_state()
                            == forma_render::DeviceRecoveryState::FailedFallbackCpu;
                        (res, exhausted)
                    } else {
                        return Err(FormaError::CapabilityDenied {
                            extension: String::from("render-gpu-window"),
                            reason: String::from("GPU backend unavailable"),
                        });
                    };
                    if result.is_err() {
                        self.gpu_backends.remove(&window.0);
                        crate::common::record_gpu_surface_failure(
                            &mut self.consecutive_gpu_failures,
                            &mut self.gpu_fallback_cpu,
                            exhausted,
                        );
                    } else {
                        self.consecutive_gpu_failures = 0;
                    }
                    result?;
                    return Ok(if damage.is_empty() {
                        PresentOutcome::PresentedFull
                    } else {
                        PresentOutcome::PresentedPartial {
                            rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                        }
                    });
                }
                #[cfg(not(all(target_os = "android", feature = "gpu")))]
                {
                    let _ = (scene, damage, viewport, scale_factor);
                    return Err(FormaError::CapabilityDenied {
                        extension: "platform.android".to_owned(),
                        reason: "AndroidSurface does not support SceneDirect without gpu feature"
                            .to_owned(),
                    });
                }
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

#[cfg(all(test, target_os = "android"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::RecordedSceneFrame;

    use super::*;

    #[test]
    fn android_surface_ident_input_avoids_looper_id_main_collision() {
        assert_ne!(IDENT_INPUT, ffi::LOOPER_ID_MAIN);
        assert_eq!(IDENT_INPUT, ffi::LOOPER_ID_INPUT);
    }

    #[test]
    fn android_surface_capabilities_advertise_gpu_surface_only_when_gpu_enabled() {
        let surface = AndroidSurface::new();
        assert!(
            surface
                .capabilities()
                .contains(PlatformCapabilities::PRESENT_PIXELS)
        );
        assert_eq!(
            surface
                .capabilities()
                .contains(PlatformCapabilities::GPU_SURFACE),
            cfg!(all(target_os = "android", feature = "gpu"))
        );
        assert!(
            !surface
                .capabilities()
                .contains(PlatformCapabilities::MULTI_WINDOW)
        );
        assert!(surface.capabilities().contains(PlatformCapabilities::IME));
        assert!(
            surface
                .capabilities()
                .contains(PlatformCapabilities::CLIPBOARD)
        );
        assert!(
            surface
                .capabilities()
                .contains(PlatformCapabilities::SAFE_AREA)
        );
    }

    #[test]
    fn android_capabilities_advertise_safe_area_ime_clipboard() {
        let caps = AndroidSurface::new().capabilities();
        assert!(caps.contains(PlatformCapabilities::SAFE_AREA));
        assert!(caps.contains(PlatformCapabilities::IME));
        assert!(caps.contains(PlatformCapabilities::CLIPBOARD));
    }

    #[test]
    fn android_surface_jni_bridge_forwards_events_insets_and_ax() {
        use forma_kernel::{ColorScheme, ContrastMode};

        let mut surface = AndroidSurface::new();
        surface.push_touch_event(WindowId(1), 0, 10.0, 20.0);
        surface.push_touch_event(WindowId(1), 0, f32::NAN, 20.0);
        surface.push_key_event(WindowId(1), 66, true, true);
        surface.push_composition_began();
        surface.push_composition_updated("a");
        surface.push_composition_ended("あ");
        surface.push_text_input("!");
        surface.push_composition_cancelled();
        surface.push_back_invoked();
        let insets = AndroidSafeInsets::new(24.0, 0.0, 16.0, 0.0).unwrap();
        surface.set_safe_area(insets);
        surface.push_environment_event(AndroidEnvironmentEvent::ColorSchemeChanged(
            ColorScheme::Dark,
        ));
        surface.push_environment_event(AndroidEnvironmentEvent::ContrastModeChanged(
            ContrastMode::High,
        ));
        surface.push_environment_event(AndroidEnvironmentEvent::ReducedMotionChanged(true));
        surface.push_environment_event(AndroidEnvironmentEvent::DynamicAccentChanged([
            1, 2, 3, 255,
        ]));
        assert_eq!(surface.take_native_events().len(), 2);
        assert_eq!(surface.take_ime_events().len(), 5);
        assert_eq!(surface.take_back_invoked_count(), 1);
        assert_eq!(surface.safe_area(), insets);
        assert_eq!(surface.take_environment_events().len(), 4);
        assert!(surface.accessibility_elements().is_empty());
        assert_eq!(surface.accessibility_focus(), None);
        surface.push_semantic_action(999, AxAction::Press);
        assert!(surface.take_semantic_actions().is_empty());
    }

    #[test]
    fn android_surface_rejects_unknown_window_close_and_scene_direct() {
        let mut surface = AndroidSurface::new();
        let unknown = WindowId(999);
        assert!(matches!(
            surface.close(unknown),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.open(&WindowSpec::new("android", 100, 100)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.present_frame(
                unknown,
                PresentFrame::SceneDirect {
                    scene: Arc::new(RecordedSceneFrame {
                        frame_index: 0,
                        items: Vec::new(),
                    }),
                    damage: Vec::new(),
                    viewport: Size {
                        width: 10.0,
                        height: 10.0,
                    },
                    scale_factor: 1.0,
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(
            !surface
                .capabilities()
                .contains(PlatformCapabilities::CURSOR)
        );
        assert!(matches!(
            surface.set_cursor(unknown, forma_kernel::CursorIcon::Pointer),
            Err(FormaError::CapabilityDenied { ref extension, .. }) if extension == "cursor"
        ));
    }
}

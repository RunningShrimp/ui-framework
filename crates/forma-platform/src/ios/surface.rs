//! iOS 表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。

#[cfg(feature = "gpu")]
use std::collections::BTreeMap;
#[cfg(feature = "gpu")]
use std::sync::Arc;
use std::time::Duration;

use forma_kernel::{FormaError, NodeId};
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    AxAction, PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Size,
    Surface, WindowId, WindowSpec,
};

use crate::common::blit::convert_rgba_to_bgra_opaque;
use crate::common::surface_core::SurfaceCore;
use crate::{OpaqueBufferHandle, OpaqueLayerHandle};

use crate::ios::ffi;
#[cfg(feature = "gpu")]
use crate::ios::ios_physical_dims;
use crate::ios::keymap::map_ios_key;
use crate::ios::{
    IosAxElement, IosEnvironmentEvent, IosHostState, IosSafeInsets, validate_scale_factor,
};

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// iOS 平台表面(`Surface` + `PresentTarget` 的 CoreVideo + Metal 实现)。
///
/// 字段声明顺序具有安全性含义:Rust 按自上而下顺序 `Drop`,故 `gpu_backend` 必须排在
/// `core` / `pending_layer` 之前,确保 `wgpu::Surface` 在层句柄释放前销毁。
pub struct IosSurface {
    #[cfg(feature = "gpu")]
    gpu_backend: Option<forma_render::GpuWindowBackend>,
    #[cfg(feature = "gpu")]
    gpu_recovery_gen: u64,
    #[cfg(feature = "gpu")]
    gpu_size: (u16, u16),
    #[cfg(feature = "gpu")]
    gpu_fallback_cpu: bool,
    #[cfg(feature = "gpu")]
    consecutive_gpu_failures: u8,
    core: SurfaceCore<OpaqueLayerHandle>,
    active_window: Option<WindowId>,
    pending_layer: Option<OpaqueLayerHandle>,
    /// 呈现缓存:`CVPixelBuffer`(尺寸变化时释放旧缓冲并重建;`Drop` 时释放)。
    pixel_buffer: Option<ffi::OwnedPixelBuffer>,
    buffer_width: u32,
    buffer_height: u32,
    bgra: Vec<u8>,
    #[cfg(feature = "gpu")]
    registered_fonts: BTreeMap<u64, Arc<[u8]>>,
    host: IosHostState,
    drag_tracker: crate::common::drag_drop::DragDropTracker,
    clipboard_bridge: crate::common::stub::BridgeSlot<dyn crate::ios::IosClipboardBridge>,
    permission_bridge: crate::common::stub::BridgeSlot<dyn crate::shell::OsPermissionBridge>,
    pending_shell_events: std::collections::VecDeque<crate::shell::ShellEvent>,
}

impl std::fmt::Debug for IosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IosSurface")
            .field("windows", &self.core.len())
            .field("buffer_width", &self.buffer_width)
            .field("buffer_height", &self.buffer_height)
            .field("safe_area", &self.host.safe_area())
            .finish_non_exhaustive()
    }
}

impl Drop for IosSurface {
    fn drop(&mut self) {
        self.release_gpu_backend();
        self.release_buffer();
    }
}

impl IosSurface {
    /// 构造表面;`attach_layer` 之后 `open`。
    #[must_use]
    pub fn new() -> Self {
        crate::install_system_locale_provider();
        Self {
            #[cfg(feature = "gpu")]
            gpu_backend: None,
            #[cfg(feature = "gpu")]
            gpu_recovery_gen: 0,
            #[cfg(feature = "gpu")]
            gpu_size: (0, 0),
            #[cfg(feature = "gpu")]
            gpu_fallback_cpu: false,
            #[cfg(feature = "gpu")]
            consecutive_gpu_failures: 0,
            core: SurfaceCore::new(),
            active_window: None,
            pending_layer: None,
            pixel_buffer: None,
            buffer_width: 0,
            buffer_height: 0,
            bgra: Vec::new(),
            #[cfg(feature = "gpu")]
            registered_fonts: BTreeMap::new(),
            host: IosHostState::new(),
            drag_tracker: crate::common::drag_drop::DragDropTracker::new(),
            clipboard_bridge: crate::common::stub::BridgeSlot::default(),
            permission_bridge: crate::common::stub::BridgeSlot::default(),
            pending_shell_events: std::collections::VecDeque::new(),
        }
    }

    /// Install or clear an optional Swift host permission callback bridge (`SPEC-V6-04-R6`).
    pub fn set_permission_bridge(
        &mut self,
        bridge: Option<std::sync::Arc<dyn crate::shell::OsPermissionBridge>>,
    ) {
        self.permission_bridge.set(bridge);
    }

    /// Install or clear an optional Swift host `UIPasteboard` / `UIDragInteraction` bridge.
    pub fn set_clipboard_bridge(
        &mut self,
        bridge: Option<std::sync::Arc<dyn crate::ios::IosClipboardBridge>>,
    ) {
        self.clipboard_bridge.set(bridge);
    }

    /// 读取 iOS 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
    ///
    /// # Errors
    /// 未挂接桥或系统拒绝时返回 [`FormaError::CapabilityDenied`]。
    pub fn read_clipboard_payload(&self) -> Result<forma_kernel::ClipboardPayload, FormaError> {
        let Some(bridge) = self.clipboard_bridge.as_deref() else {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "iOS UIPasteboard bridge not attached",
            ));
        };
        let payload = bridge.read_clipboard()?;
        crate::common::drag_drop::validate_platform_clipboard_payload(&payload)?;
        Ok(payload)
    }

    /// 写入 iOS 剪贴板富载荷（未挂接桥时诚实返回 `CapabilityDenied`）。
    ///
    /// # Errors
    /// 载荷非法返回 [`FormaError::InvalidOperation`]；未挂接桥返回 [`FormaError::CapabilityDenied`]。
    pub fn write_clipboard_payload(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
        let Some(bridge) = self.clipboard_bridge.as_deref() else {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "iOS UIPasteboard bridge not attached",
            ));
        };
        bridge.write_clipboard(payload)
    }

    /// 发起 iOS 拖放（未挂接桥时诚实返回 `CapabilityDenied`）。
    ///
    /// # Errors
    /// 载荷非法返回 [`FormaError::InvalidOperation`]；未挂接桥返回 [`FormaError::CapabilityDenied`]。
    pub fn start_drag_drop(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
        let Some(bridge) = self.clipboard_bridge.as_deref() else {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "iOS UIDragInteraction bridge not attached",
            ));
        };
        bridge.start_drag_drop(payload)
    }

    /// 供未来 Swift 宿主桥投递校验后的跨应用拖放事件。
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

    /// 挂接宿主 Swift 传入的安全不透明 `CALayer` 句柄;在 `open` 时生效。
    pub fn attach_layer(&mut self, layer: OpaqueLayerHandle) -> Result<(), FormaError> {
        self.pending_layer = Some(layer);
        Ok(())
    }

    /// 宿主投递键盘 HID usage code:未知键返回 `None` 并忽略(严禁误发 `Escape`)。
    pub fn push_hid_key(&mut self, id: WindowId, usage: u32, shift: bool) {
        if let Some(key) = map_ios_key(usage) {
            self.core
                .push_native(NativeEvent::KeyPressed { id, key, shift });
        }
    }

    /// 宿主投递触摸按下事件(`touchesBegan`,忽略非有限坐标与未知/已关闭窗口)。
    pub fn push_touch_began(&mut self, id: WindowId, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() || !self.is_active_open(id) {
            return;
        }
        self.core
            .push_native(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递触摸移动事件(`touchesMoved`,忽略非有限坐标与未知/已关闭窗口)。
    pub fn push_touch_moved(&mut self, id: WindowId, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() || !self.is_active_open(id) {
            return;
        }
        self.core
            .push_native(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递触摸结束事件(`touchesEnded`,忽略非有限坐标与未知/已关闭窗口)。
    pub fn push_touch_ended(&mut self, id: WindowId, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() || !self.is_active_open(id) {
            return;
        }
        self.core
            .push_native(NativeEvent::PointerReleased { id, x, y });
    }

    /// 宿主投递无损多模态指针/触控/Apple Pencil 采样(`SPEC-V4-04-R1`)。
    pub fn push_pointer_sample(
        &mut self,
        id: WindowId,
        event_type: forma_kernel::EventType,
        sample: forma_kernel::PointerSample,
        modifiers: forma_kernel::Modifiers,
    ) {
        if !self.is_active_open(id) {
            return;
        }
        self.core.push_native(NativeEvent::Pointer {
            id,
            event_type,
            sample: sample.sanitized(),
            modifiers,
        });
    }

    /// 宿主投递无损双轴滚动/动量阶段事件(`SPEC-V4-04-R1`)。
    pub fn push_scroll(
        &mut self,
        id: WindowId,
        x: f32,
        y: f32,
        delta: forma_kernel::ScrollDelta,
        modifiers: forma_kernel::Modifiers,
    ) {
        if !x.is_finite() || !y.is_finite() || !self.is_active_open(id) {
            return;
        }
        self.core.push_native(NativeEvent::Scroll {
            id,
            x,
            y,
            delta,
            modifiers,
        });
    }

    /// 宿主投递无损 4 修饰键键盘事件(`SPEC-V4-04-R1`)。
    pub fn push_key_multimodal(
        &mut self,
        id: WindowId,
        usage: u32,
        pressed: bool,
        modifiers: forma_kernel::Modifiers,
    ) {
        if !self.is_active_open(id) {
            return;
        }
        if let Some(key) = map_ios_key(usage) {
            self.core.push_native(NativeEvent::Key {
                id,
                key,
                pressed,
                modifiers,
            });
        }
    }

    /// `UITextInput` 文本提交(忽略空文本与未知/已关闭窗口)。
    pub fn push_text_input(&mut self, id: WindowId, text: &str) {
        if !text.is_empty() && self.is_active_open(id) {
            self.core.push_event(ShellEvent::TextInput {
                id,
                text: text.to_owned(),
            });
        }
    }

    /// `UITextInput` 输入法组合开始(忽略未知/已关闭窗口)。
    pub fn push_composition_began(&mut self, id: WindowId) {
        if self.is_active_open(id) {
            self.core.push_event(ShellEvent::CompositionBegan { id });
        }
    }

    /// `UITextInput` 输入法预编辑更新(忽略未知/已关闭窗口)。
    pub fn push_composition_updated(&mut self, id: WindowId, text: &str) {
        if self.is_active_open(id) {
            self.core.push_event(ShellEvent::CompositionUpdated {
                id,
                text: text.to_owned(),
            });
        }
    }

    /// `UITextInput` 输入法组合提交(忽略未知/已关闭窗口)。
    pub fn push_composition_ended(&mut self, id: WindowId, text: &str) {
        if self.is_active_open(id) {
            self.core.push_event(ShellEvent::CompositionEnded {
                id,
                text: text.to_owned(),
            });
        }
    }

    /// `UITextInput` 输入法组合取消(忽略未知/已关闭窗口)。
    pub fn push_composition_cancelled(&mut self, id: WindowId) {
        if self.is_active_open(id) {
            self.core
                .push_event(ShellEvent::CompositionCancelled { id });
        }
    }

    /// 更新安全区四边内边距(非有限或负值拒绝且保持原值不变)。
    ///
    /// # Errors
    /// 任一边非有限或为负时返回 [`FormaError::InvalidOperation`]。
    pub fn set_safe_area(&mut self, insets: IosSafeInsets) -> Result<(), FormaError> {
        self.host.set_safe_area(insets)
    }

    /// 查询当前安全区四边内边距。
    #[must_use]
    pub const fn safe_area(&self) -> IosSafeInsets {
        self.host.safe_area()
    }

    /// 更新指定打开窗口的缩放因子并推送 [`ShellEvent::ScaleChanged`]。
    ///
    /// # Errors
    /// `scale` 非有限/非正或窗口未知/已关闭时返回 [`FormaError::InvalidOperation`]。
    pub fn set_scale_factor(&mut self, id: WindowId, scale: f32) -> Result<(), FormaError> {
        let scale = validate_scale_factor(scale)?;
        let window = self.core.get_mut(id).filter(|w| w.open).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("iOS 窗口 {id:?} 未打开或已关闭"),
            }
        })?;
        window.scale_factor = scale;
        let (width, height) = (window.width, window.height);
        self.core.push_event(ShellEvent::ScaleChanged {
            id,
            scale_factor: scale,
        });
        if self.active_window == Some(id) {
            self.sync_gpu_size(width as f32, height as f32, scale);
        }
        Ok(())
    }

    /// 推入一条系统环境偏好变更事件(FIFO 有界队列,上限 `256`)。
    pub fn push_environment_event(&mut self, event: IosEnvironmentEvent) {
        self.host.push_environment_event(event);
    }

    /// 排空待消费的系统环境偏好变更事件。
    #[must_use]
    pub fn take_environment_events(&mut self) -> Vec<IosEnvironmentEvent> {
        self.host.take_environment_events()
    }

    /// 应用一条 AccessKit v3 增量语义载荷(失败时整体拒绝,不污染现有快照)。
    ///
    /// # Errors
    /// 载荷非法时返回 [`FormaError::InvalidOperation`]。
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        self.host.apply_accesskit(bytes)
    }

    /// 当前 VoiceOver / AccessKit 元素快照。
    #[must_use]
    pub fn accessibility_elements(&self) -> Vec<IosAxElement> {
        self.host.accessibility_elements()
    }

    /// 当前无障碍焦点节点 ID。
    #[must_use]
    pub const fn accessibility_focus(&self) -> Option<u64> {
        self.host.accessibility_focus()
    }

    /// 推入一条 VoiceOver 反向语义动作(FIFO 有界队列,上限 `256`)。
    pub fn push_semantic_action(&mut self, raw_node_id: u64, action: AxAction) {
        self.host.push_semantic_action(raw_node_id, action);
    }

    /// 排空已解析的 VoiceOver 反向语义动作(过滤已移除或未知节点 ID)。
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        self.host.take_semantic_actions()
    }

    /// 焦点变化(宿主 UIKit 回调时调用):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 视口变化(宿主 viewLayoutMargins 回调时调用):释放旧缓冲、同步 GPU 交换链并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.release_buffer();
        if let Some(id) = self.active_window
            && let Some(window) = self.core.get_mut(id)
            && window.open
        {
            window.width = width;
            window.height = height;
            let scale_factor = window.scale_factor;
            self.core.push_event(ShellEvent::Resized {
                id,
                width,
                height,
                scale_factor,
            });
            self.sync_gpu_size(width as f32, height as f32, scale_factor);
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    /// 当前呈现缓冲的不透明句柄(`None` = 尚未 present 或已释放)。
    #[must_use]
    pub fn pixel_buffer(&self) -> Option<OpaqueBufferHandle> {
        self.pixel_buffer
            .as_ref()
            .and_then(ffi::OwnedPixelBuffer::as_handle)
    }

    fn is_active_open(&self, id: WindowId) -> bool {
        self.active_window == Some(id) && self.core.is_open(id)
    }

    fn release_gpu_backend(&mut self) {
        #[cfg(feature = "gpu")]
        {
            self.gpu_backend = None;
            self.gpu_size = (0, 0);
        }
    }

    fn sync_gpu_size(&mut self, width: f32, height: f32, scale_factor: f32) {
        #[cfg(feature = "gpu")]
        {
            match ios_physical_dims(width, height, scale_factor) {
                Some((pw, ph)) => {
                    if let Some(backend) = self.gpu_backend.as_mut()
                        && self.gpu_size != (pw, ph)
                    {
                        backend.resize(pw, ph);
                        self.gpu_size = (pw, ph);
                    }
                }
                None => self.release_gpu_backend(),
            }
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = (width, height, scale_factor);
        }
    }

    fn release_buffer(&mut self) {
        self.pixel_buffer = None;
        self.buffer_width = 0;
        self.buffer_height = 0;
    }

    /// 确保 `IOSurface`-backed `CVPixelBuffer` 缓存与帧尺寸一致(尺寸变化时释放旧缓冲并重建)。
    fn ensure_buffer(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        if self.pixel_buffer.is_some() && self.buffer_width == width && self.buffer_height == height
        {
            return Ok(());
        }
        self.release_buffer();
        self.pixel_buffer = Some(ffi::OwnedPixelBuffer::create(width, height)?);
        self.buffer_width = width;
        self.buffer_height = height;
        Ok(())
    }

    fn validate_active_present_window(&self, window: WindowId) -> Result<(), FormaError> {
        if !self.core.get(window).is_some_and(|w| w.open) {
            return Err(FormaError::InvalidOperation {
                reason: format!("iOS 窗口 {window:?} 未打开或已关闭"),
            });
        }
        if self.active_window != Some(window) {
            return Err(FormaError::InvalidOperation {
                reason: format!("iOS 单缓冲目标不匹配窗口 {window:?}"),
            });
        }
        Ok(())
    }
}

impl Default for IosSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::shell::OsShell for IosSurface {
    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        crate::shell::query_permission_via_bridge(self.permission_bridge.as_deref(), "iOS", kind)
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        crate::shell::request_permission_via_bridge(self.permission_bridge.as_deref(), "iOS", kind)
    }

    /// Forwarded from `UISceneDelegate::scene(_:openURLContexts:)`.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        self.pending_shell_events.drain(..).collect()
    }
}

impl Surface for IosSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.active_window.is_some() {
            return Err(FormaError::CapabilityDenied {
                extension: "platform.ios".to_owned(),
                reason: "iOS single-window surface already has an open window".to_owned(),
            });
        }
        let Some(layer) = self.pending_layer.take() else {
            return Err(FormaError::InvalidOperation {
                reason: "iOS 后端需先 attach_layer(OpaqueLayerHandle)".to_owned(),
            });
        };
        let id = self.core.insert_window(layer, spec, true);
        self.active_window = Some(id);
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if self.is_active_open(id) {
            // 先释放 Metal Surface 后端,再标记窗口关闭并释放像素缓冲。
            self.release_gpu_backend();
        }
        if self.core.close_window_checked(id, "iOS")?.is_some() {
            if self.active_window == Some(id) {
                self.active_window = None;
            }
            self.release_buffer();
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "iOS")?;
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "iOS")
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
            | PlatformCapabilities::IME
            | PlatformCapabilities::ACCESSIBILITY
            | PlatformCapabilities::SAFE_AREA;
        if cfg!(feature = "gpu") {
            base | PlatformCapabilities::GPU_SURFACE
        } else {
            base
        }
    }
}

impl PresentTarget for IosSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
    }

    #[cfg(feature = "gpu")]
    fn supports_scene_direct(&self) -> bool {
        crate::common::scene_direct_supported(
            self.active_window.is_some_and(|id| self.core.is_open(id)),
            self.gpu_fallback_cpu,
        )
    }

    #[cfg(feature = "gpu")]
    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        if font_id == 0 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("font_id must be non-zero"),
            });
        }
        if let Some(backend) = self.gpu_backend.as_mut() {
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
        let pixels = match frame {
            PresentFrame::CpuPixels { pixels, .. } => pixels,
            PresentFrame::SceneDirect {
                scene,
                damage,
                viewport,
                scale_factor,
            } => {
                #[cfg(feature = "gpu")]
                {
                    self.validate_active_present_window(window)?;
                    let (layer, win_w, win_h) = self
                        .core
                        .get(window)
                        .filter(|w| w.open)
                        .map(|w| (w.handle, w.width, w.height))
                        .ok_or_else(|| FormaError::InvalidOperation {
                            reason: format!("iOS 窗口 {window:?} 未打开或已关闭"),
                        })?;
                    if win_w == 0 || win_h == 0 {
                        self.release_gpu_backend();
                        return Err(FormaError::InvalidOperation {
                            reason: format!("iOS 窗口尺寸必须非零,当前 {win_w}x{win_h}"),
                        });
                    }
                    let Some((pw, ph)) =
                        ios_physical_dims(viewport.width, viewport.height, scale_factor)
                    else {
                        return Err(FormaError::InvalidOperation {
                            reason: format!(
                                "iOS SceneDirect 视口或缩放因子非法: {}x{} @ {scale_factor}",
                                viewport.width, viewport.height
                            ),
                        });
                    };
                    if self.gpu_fallback_cpu {
                        return Err(FormaError::CapabilityDenied {
                            extension: String::from("render-gpu-window"),
                            reason: String::from("iOS GPU recovery exhausted; fallback to CPU"),
                        });
                    }
                    if self.gpu_backend.is_none() {
                        let config = ffi::screen_gpu_config();
                        let mut backend = match ffi::attach_gpu_window(layer, pw, ph, config) {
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
                        #[cfg(target_os = "ios")]
                        ffi::configure_metal_layer_color_space(
                            layer,
                            backend.effective_color_space(),
                        );
                        self.gpu_recovery_gen = backend.recovery_generation();
                        for (&font_id, bytes) in &self.registered_fonts {
                            backend.register_font_bytes(font_id, Arc::clone(bytes))?;
                        }
                        self.gpu_backend = Some(backend);
                        self.gpu_size = (pw, ph);
                    } else if self.gpu_size != (pw, ph)
                        && let Some(backend) = self.gpu_backend.as_mut()
                    {
                        backend.resize(pw, ph);
                        self.gpu_size = (pw, ph);
                    }
                    let (result, exhausted) = if let Some(backend) = self.gpu_backend.as_mut() {
                        let res = if damage.is_empty() {
                            backend.present_frame(&scene).map(|_| ())
                        } else {
                            backend.present_frame_damaged(&scene, &damage).map(|_| ())
                        };
                        if backend.recovery_generation() != self.gpu_recovery_gen {
                            #[cfg(target_os = "ios")]
                            ffi::configure_metal_layer_color_space(
                                layer,
                                backend.effective_color_space(),
                            );
                            self.gpu_recovery_gen = backend.recovery_generation();
                        }
                        let exhausted = backend.device_recovery_state()
                            == forma_render::DeviceRecoveryState::FailedFallbackCpu;
                        (res, exhausted)
                    } else {
                        return Err(FormaError::CapabilityDenied {
                            extension: "render-gpu-window".to_owned(),
                            reason: "iOS GPU backend unavailable".to_owned(),
                        });
                    };
                    if result.is_err() {
                        // 报错即丢弃后端并记录失败预算,达上限后锁定 CPU 回落。
                        self.release_gpu_backend();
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
                #[cfg(not(feature = "gpu"))]
                {
                    let _ = (scene, damage, viewport, scale_factor);
                    return Err(FormaError::CapabilityDenied {
                        extension: "platform.ios".to_owned(),
                        reason: "IosSurface does not support SceneDirect without gpu feature"
                            .to_owned(),
                    });
                }
            }
        };
        self.validate_active_present_window(window)?;
        if pixels.width != self.buffer_width || pixels.height != self.buffer_height {
            self.ensure_buffer(pixels.width, pixels.height)?;
        }
        convert_rgba_to_bgra_opaque(&pixels.rgba, &mut self.bgra);
        let buf = self
            .pixel_buffer
            .as_mut()
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "CVPixelBuffer 未初始化".to_owned(),
            })?;
        buf.blit_bgra(&self.bgra, pixels.width, pixels.height)?;
        Ok(PresentOutcome::PresentedFull)
    }
}

#[cfg(all(test, target_os = "ios"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::{PixelBuffer, RecordedSceneFrame};
    use forma_runtime::native::NativeKey;

    use super::*;
    use crate::ios::keymap::HID_USAGE_RETURN_OR_ENTER;

    fn dummy_layer() -> OpaqueLayerHandle {
        OpaqueLayerHandle::from_raw_addr(0x1000).unwrap()
    }

    fn test_frame(width: u32, height: u32) -> PresentFrame {
        let pixels = PixelBuffer {
            width,
            height,
            rgba: vec![0x42; (width * height * 4) as usize],
        };
        PresentFrame::CpuPixels {
            pixels: Arc::new(pixels),
            damage: Vec::new(),
        }
    }

    #[test]
    fn ios_surface_capabilities_match_feature_flags() {
        let surface = IosSurface::new();
        let caps = surface.capabilities();
        let mut expected = PlatformCapabilities::PRESENT_PIXELS
            | PlatformCapabilities::IME
            | PlatformCapabilities::ACCESSIBILITY
            | PlatformCapabilities::SAFE_AREA;
        if cfg!(feature = "gpu") {
            expected |= PlatformCapabilities::GPU_SURFACE;
        }
        assert_eq!(caps, expected);
        assert!(!caps.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(!caps.contains(PlatformCapabilities::CLIPBOARD));
        assert!(!caps.contains(PlatformCapabilities::NATIVE_MENU));
        assert_eq!(surface.pixel_buffer(), None);
        assert!(format!("{surface:?}").contains("IosSurface"));
    }

    #[test]
    fn ios_surface_open_requires_attached_layer() {
        let mut surface = IosSurface::new();
        assert!(matches!(
            surface.open(&WindowSpec::new("ios", 100, 100)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn ios_surface_unknown_window_close_and_query_guards() {
        let mut surface = IosSurface::new();
        let unknown = WindowId(999);
        assert_eq!(Surface::size(&surface, unknown), None);
        assert_eq!(surface.scale_factor(unknown), None);
        assert!(!surface.is_open(unknown));
        assert!(matches!(
            surface.close(unknown),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_title(unknown, "x"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.request_redraw(unknown),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(surface.pixel_buffer(), None);
    }

    #[test]
    fn ios_surface_present_frame_rejects_scene_direct_and_closed_window() {
        let mut surface = IosSurface::new();
        let scene_frame = |width: f32, height: f32, scale_factor: f32| PresentFrame::SceneDirect {
            scene: Arc::new(RecordedSceneFrame {
                frame_index: 0,
                items: Vec::new(),
            }),
            damage: Vec::new(),
            viewport: Size { width, height },
            scale_factor,
        };
        let scene_err = surface.present_frame(WindowId(42), scene_frame(10.0, 10.0, 1.0));
        if cfg!(feature = "gpu") {
            assert!(matches!(
                scene_err,
                Err(FormaError::InvalidOperation { .. })
            ));
        } else {
            assert!(matches!(
                scene_err,
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        assert!(matches!(
            surface.present_frame(WindowId(42), test_frame(4, 4)),
            Err(FormaError::InvalidOperation { .. })
        ));

        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 16, 16)).unwrap();
        if cfg!(feature = "gpu") {
            assert!(matches!(
                surface.present_frame(WindowId(999), scene_frame(16.0, 16.0, 1.0)),
                Err(FormaError::InvalidOperation { .. })
            ));
            assert!(matches!(
                surface.present_frame(id, scene_frame(0.0, 16.0, 1.0)),
                Err(FormaError::InvalidOperation { .. })
            ));
            assert!(matches!(
                surface.present_frame(id, scene_frame(16.0, 16.0, f32::NAN)),
                Err(FormaError::InvalidOperation { .. })
            ));
            assert!(matches!(
                surface.present_frame(id, scene_frame(16.0, 0.0, 2.0)),
                Err(FormaError::InvalidOperation { .. })
            ));
        }
        surface.close(id).unwrap();
        assert!(!surface.is_open(id));
        // Repeated close on an already-closed known window is idempotent.
        surface.close(id).unwrap();
        assert_eq!(surface.pixel_buffer(), None);
        assert!(matches!(
            surface.present_frame(id, test_frame(4, 4)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn ios_surface_ime_lifecycle_and_closed_window_guard() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 32, 32)).unwrap();
        let _ = surface.poll();

        let wrong = WindowId(999);
        surface.push_text_input(wrong, "ignored");
        surface.push_composition_began(wrong);
        surface.push_composition_updated(wrong, "ni");
        surface.push_composition_ended(wrong, "你");
        surface.push_composition_cancelled(wrong);
        assert!(surface.poll().is_empty());

        surface.push_text_input(id, "");
        surface.push_text_input(id, "a");
        surface.push_composition_began(id);
        surface.push_composition_updated(id, "ni");
        surface.push_composition_updated(id, "");
        surface.push_composition_ended(id, "你");
        surface.push_composition_cancelled(id);
        assert_eq!(
            surface.poll(),
            vec![
                ShellEvent::TextInput {
                    id,
                    text: "a".to_owned(),
                },
                ShellEvent::CompositionBegan { id },
                ShellEvent::CompositionUpdated {
                    id,
                    text: "ni".to_owned(),
                },
                ShellEvent::CompositionUpdated {
                    id,
                    text: String::new(),
                },
                ShellEvent::CompositionEnded {
                    id,
                    text: "你".to_owned(),
                },
                ShellEvent::CompositionCancelled { id },
            ]
        );

        surface.close(id).unwrap();
        surface.push_text_input(id, "after-close");
        surface.push_composition_began(id);
        assert!(surface.poll().is_empty());
    }

    #[test]
    fn ios_surface_scale_safe_area_env_and_accesskit_bridge() {
        use forma_kernel::{AccessibilityTree, ColorScheme, ContrastMode, NodeId, Role};
        use forma_runtime::encode_tree_update;

        let mut surface = IosSurface::new();
        assert!(matches!(
            surface.set_scale_factor(WindowId(1), 2.0),
            Err(FormaError::InvalidOperation { .. })
        ));
        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 32, 32)).unwrap();
        let _ = surface.poll();

        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                surface.set_scale_factor(id, bad),
                Err(FormaError::InvalidOperation { .. })
            ));
        }
        assert_eq!(surface.scale_factor(id), Some(1.0));
        surface.set_scale_factor(id, 3.0).unwrap();
        assert_eq!(surface.scale_factor(id), Some(3.0));
        assert_eq!(
            surface.poll(),
            vec![ShellEvent::ScaleChanged {
                id,
                scale_factor: 3.0,
            }]
        );

        let insets = IosSafeInsets {
            top: 59.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        };
        surface.set_safe_area(insets).unwrap();
        assert_eq!(surface.safe_area(), insets);
        assert!(
            surface
                .set_safe_area(IosSafeInsets {
                    top: -1.0,
                    ..insets
                })
                .is_err()
        );

        surface.push_environment_event(IosEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark));
        surface.push_environment_event(IosEnvironmentEvent::ContrastModeChanged(
            ContrastMode::ForcedColors,
        ));
        surface.push_environment_event(IosEnvironmentEvent::ReducedMotionChanged(true));
        assert_eq!(surface.take_environment_events().len(), 3);

        let mut tree = AccessibilityTree::default();
        let n = NodeId {
            index: 3,
            generation: 1,
        };
        let packed = (u64::from(n.index) << 32) | u64::from(n.generation);
        tree.register(n, Role::Button, "确认").unwrap();
        tree.set_focus(Some(n)).unwrap();
        let bytes = encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        surface.apply_accesskit(&bytes).unwrap();
        assert_eq!(surface.accessibility_focus(), Some(packed));
        assert_eq!(surface.accessibility_elements().len(), 1);
        surface.push_semantic_action(packed, AxAction::Press);
        assert_eq!(surface.take_semantic_actions(), vec![(n, AxAction::Press)]);

        surface.close(id).unwrap();
        assert!(matches!(
            surface.set_scale_factor(id, 2.0),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn ios_surface_resize_releases_buffer_and_emits_resized_event() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 4, 4)).unwrap();
        assert_eq!(surface.poll(), vec![ShellEvent::Opened { id }]);

        let outcome = surface.present_frame(id, test_frame(4, 4)).unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert!(surface.pixel_buffer().is_some());

        surface.resize(8, 6);
        assert_eq!(surface.pixel_buffer(), None);
        let events = surface.poll();
        assert!(matches!(
            events.as_slice(),
            [ShellEvent::Resized {
                id: ev_id,
                width: 8,
                height: 6,
                ..
            }] if *ev_id == id
        ));
        surface.close(id).unwrap();
        assert_eq!(surface.pixel_buffer(), None);
    }

    #[test]
    fn ios_surface_events_push_and_drain_safely() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 32, 32)).unwrap();
        let _ = surface.poll();

        // Unknown HID usage (0xFFFF) must be ignored rather than emitting Escape.
        surface.push_hid_key(id, 0xFFFF, false);
        surface.push_hid_key(id, HID_USAGE_RETURN_OR_ENTER, true);
        surface.push_touch_began(id, f32::NAN, 2.0);
        surface.push_touch_moved(id, 3.0, f32::INFINITY);
        surface.push_touch_ended(id, f32::NEG_INFINITY, 6.0);
        surface.push_touch_began(WindowId(999), 1.0, 2.0);
        surface.push_touch_moved(WindowId(999), 3.0, 4.0);
        surface.push_touch_ended(WindowId(999), 5.0, 6.0);
        surface.push_touch_began(id, 1.0, 2.0);
        surface.push_touch_moved(id, 3.0, 4.0);
        surface.push_touch_ended(id, 5.0, 6.0);
        surface.set_focus(id, false);

        assert_eq!(
            surface.take_native_events(),
            vec![
                NativeEvent::KeyPressed {
                    id,
                    key: NativeKey::Enter,
                    shift: true,
                },
                NativeEvent::PointerPressed { id, x: 1.0, y: 2.0 },
                NativeEvent::PointerMoved { id, x: 3.0, y: 4.0 },
                NativeEvent::PointerReleased { id, x: 5.0, y: 6.0 },
            ]
        );
        assert_eq!(
            surface.poll(),
            vec![ShellEvent::FocusChanged { id, focused: false }]
        );

        surface.close(id).unwrap();
        surface.push_touch_began(id, 1.0, 2.0);
        surface.push_touch_moved(id, 3.0, 4.0);
        surface.push_touch_ended(id, 5.0, 6.0);
        assert!(surface.take_native_events().is_empty());
    }

    #[test]
    fn ios_surface_reopen_after_close_presents_to_new_window() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let first = surface.open(&WindowSpec::new("ios-1", 4, 4)).unwrap();
        surface.close(first).unwrap();
        assert!(!surface.is_open(first));
        assert_eq!(surface.pixel_buffer(), None);

        surface.attach_layer(dummy_layer()).unwrap();
        let second = surface.open(&WindowSpec::new("ios-2", 6, 6)).unwrap();
        assert_ne!(second, first);
        assert!(surface.is_open(second));
        let outcome = surface.present_frame(second, test_frame(6, 6)).unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert!(surface.pixel_buffer().is_some());
        surface.close(second).unwrap();
    }

    #[test]
    fn ios_surface_rejects_second_open_while_window_is_active() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let first = surface.open(&WindowSpec::new("ios-1", 4, 4)).unwrap();
        let _ = surface.poll();

        surface.attach_layer(dummy_layer()).unwrap();
        assert!(matches!(
            surface.open(&WindowSpec::new("ios-2", 6, 6)),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "platform.ios"
        ));
        assert!(surface.is_open(first));

        surface.close(first).unwrap();
        assert!(!surface.is_open(first));

        surface.attach_layer(dummy_layer()).unwrap();
        let second = surface.open(&WindowSpec::new("ios-2", 6, 6)).unwrap();
        assert_ne!(second, first);
        let _ = surface.poll();

        surface.resize(10, 8);
        assert_eq!(
            Surface::size(&surface, first),
            Some(Size {
                width: 4.0,
                height: 4.0,
            })
        );
        assert_eq!(
            Surface::size(&surface, second),
            Some(Size {
                width: 10.0,
                height: 8.0,
            })
        );
        assert!(matches!(
            surface.poll().as_slice(),
            [ShellEvent::Resized {
                id,
                width: 10,
                height: 8,
                ..
            }] if *id == second
        ));

        let outcome = surface.present_frame(second, test_frame(10, 8)).unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert!(surface.pixel_buffer().is_some());

        surface.close(second).unwrap();
        surface.resize(12, 12);
        assert!(surface.poll().is_empty());
        assert_eq!(
            Surface::size(&surface, second),
            Some(Size {
                width: 10.0,
                height: 8.0,
            })
        );
        assert!(
            !surface
                .capabilities()
                .contains(PlatformCapabilities::CURSOR)
        );
        assert!(matches!(
            surface.set_cursor(second, forma_kernel::CursorIcon::Pointer),
            Err(FormaError::CapabilityDenied { ref extension, .. }) if extension == "cursor"
        ));
    }
}

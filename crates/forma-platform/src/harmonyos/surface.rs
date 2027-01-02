//! 鸿蒙表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。
//!
//! 通过 [`HarmonySurfaceAdapter`] 驱动 `OH_ArkUI_SurfaceHolder` 生命周期、避让区与
//! `VK_OHOS_SURFACE` GPU 直通(不可用时自动回退 `OH_NativeWindow` CPU 拷贝,`SPEC-V3-03-R1`)。

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use forma_kernel::{FormaError, KeyModifiers, NodeId, PointerButton};
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    AxAction, PlatformCapabilities, PresentDecision, PresentFrame, PresentOutcome, PresentTarget,
    ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::OpaqueWindowHandle;
use crate::common::surface_core::SurfaceCore;

use crate::harmonyos::desktop_2in1::ImmersiveTitlebarChain;
use crate::harmonyos::ffi;
use crate::harmonyos::framebuffer::{HarmonyFormFactor, NativeRegionRect, sanitize_damage_region};
use crate::harmonyos::ime_a11y::{
    OhosA11yElement, OhosA11yInput, OhosAccessibilityBridge, ohos_semantic_to_ax_action,
};
use crate::harmonyos::keymap::map_harmonyos_key_full;
use crate::harmonyos::stage::{
    HarmonyAvoidAreaType, HarmonySafeInsets, HarmonySurfaceAdapter, OhosAxisEvent, OhosHoverEvent,
    OhosInputQueue, OhosPresentPath, OhosTouchPoint,
};

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);
/// 等待 `RequestBuffer` 同步栅栏的超时上限(毫秒),避免异常合成器卡死主线程。
const FENCE_WAIT_TIMEOUT_MS: i32 = 1_000;
/// 辅助队列(修饰键/指针按键/双轴滚轮)FIFO 上限,防止宿主未排空时无界增长。
const MAX_SIDE_QUEUE_EVENTS: usize = 256;

fn push_bounded<T>(queue: &mut Vec<T>, item: T) {
    if queue.len() >= MAX_SIDE_QUEUE_EVENTS {
        let overflow = queue.len() + 1 - MAX_SIDE_QUEUE_EVENTS;
        queue.drain(..overflow);
    }
    queue.push(item);
}

#[cfg(test)]
type VulkanProbeFn = std::sync::Arc<dyn Fn(u64) -> Result<(), FormaError> + Send + Sync>;
#[cfg(test)]
type SceneDirectPresentFn = std::sync::Arc<
    dyn Fn(
            OpaqueWindowHandle,
            &forma_kernel::RecordedSceneFrame,
            &PresentDecision,
            (u32, u32),
            f32,
        ) -> Result<PresentOutcome, FormaError>
        + Send
        + Sync,
>;

fn checked_scene_direct_size(
    viewport: Size<f32>,
    scale_factor: f32,
) -> Result<(u32, u32), FormaError> {
    if !viewport.width.is_finite()
        || !viewport.height.is_finite()
        || viewport.width <= 0.0
        || viewport.height <= 0.0
        || !scale_factor.is_finite()
        || scale_factor <= 0.0
    {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "SceneDirect viewport/scale_factor 非法({}x{} @ {scale_factor})",
                viewport.width, viewport.height
            ),
        });
    }
    let pw_f = (f64::from(viewport.width) * f64::from(scale_factor)).round();
    let ph_f = (f64::from(viewport.height) * f64::from(scale_factor)).round();
    if !pw_f.is_finite()
        || !ph_f.is_finite()
        || pw_f < 1.0
        || ph_f < 1.0
        || pw_f > f64::from(u32::MAX)
        || ph_f > f64::from(u32::MAX)
    {
        return Err(FormaError::InvalidOperation {
            reason: format!("SceneDirect 物理尺寸越界({pw_f}x{ph_f})"),
        });
    }
    Ok((pw_f as u32, ph_f as u32))
}

fn sanitize_damage_pair(
    damage: &[forma_kernel::Rect],
    width: u32,
    height: u32,
) -> (Vec<forma_kernel::Rect>, Vec<NativeRegionRect>) {
    if damage.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let sanitized = sanitize_damage_region(damage, width, height);
    let logical = sanitized
        .iter()
        .map(|r| forma_kernel::Rect {
            x: r.x as f32,
            y: r.y as f32,
            width: r.w as f32,
            height: r.h as f32,
        })
        .collect();
    (logical, sanitized)
}

/// 鸿蒙平台表面(`Surface` + `PresentTarget` 的 ArkUI SurfaceHolder / NativeWindow 实现)。
///
/// 每个窗口拥有独立的 [`HarmonySurfaceAdapter`],避免 PC `2in1` 多窗场景下关闭或缩放
/// 某一窗口时破坏其他存活窗口的状态机与呈现路径。
pub struct HarmonyosSurface {
    core: SurfaceCore<OpaqueWindowHandle>,
    adapters: BTreeMap<u64, HarmonySurfaceAdapter>,
    default_adapter: HarmonySurfaceAdapter,
    last_window: Option<WindowId>,
    pending_window: Option<OpaqueWindowHandle>,
    form_factor: HarmonyFormFactor,
    vsync: crate::harmonyos::OhosVsyncDriver,
    last_vsync_ns: Option<u64>,
    last_modifiers: KeyModifiers,
    last_pointer_button: Option<PointerButton>,
    pending_pointer_buttons: Vec<(WindowId, PointerButton, f32, f32, bool)>,
    pending_key_modifiers: Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)>,
    pending_wheel_2d: Vec<(WindowId, f32, f32, f32, f32)>,
    pending_extended_keys: Vec<forma_runtime::ExtendedEngineInput>,
    input_queue: OhosInputQueue,
    ax_bridge: OhosAccessibilityBridge,
    pending_a11y_actions: VecDeque<(u64, AxAction)>,
    registered_fonts: BTreeMap<u64, std::sync::Arc<[u8]>>,
    clipboard_bridge:
        crate::common::stub::BridgeSlot<dyn crate::harmonyos::pc_ffi::OhosClipboardBridge>,
    permission_bridge: crate::common::stub::BridgeSlot<dyn crate::shell::OsPermissionBridge>,
    pending_shell_events: VecDeque<crate::shell::ShellEvent>,
    #[cfg(test)]
    vulkan_probe_override: Option<VulkanProbeFn>,
    #[cfg(test)]
    scene_direct_override: Option<SceneDirectPresentFn>,
}

impl std::fmt::Debug for HarmonyosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarmonyosSurface")
            .field("windows", &self.core.len())
            .field("form_factor", &self.form_factor)
            .field("present_path", &self.adapter().active_present_path())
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
        crate::install_system_locale_provider();
        Self {
            core: SurfaceCore::new(),
            adapters: BTreeMap::new(),
            default_adapter: HarmonySurfaceAdapter::new(),
            last_window: None,
            pending_window: None,
            form_factor,
            vsync: crate::harmonyos::OhosVsyncDriver::new(),
            last_vsync_ns: None,
            last_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            pending_pointer_buttons: Vec::new(),
            pending_key_modifiers: Vec::new(),
            pending_wheel_2d: Vec::new(),
            pending_extended_keys: Vec::new(),
            input_queue: OhosInputQueue::new(),
            ax_bridge: OhosAccessibilityBridge::new(),
            pending_a11y_actions: VecDeque::new(),
            registered_fonts: BTreeMap::new(),
            clipboard_bridge: crate::common::stub::BridgeSlot::default(),
            permission_bridge: crate::common::stub::BridgeSlot::default(),
            pending_shell_events: VecDeque::new(),
            #[cfg(test)]
            vulkan_probe_override: None,
            #[cfg(test)]
            scene_direct_override: None,
        }
    }

    #[cfg(test)]
    fn set_vulkan_hooks(
        &mut self,
        probe: Option<VulkanProbeFn>,
        presenter: Option<SceneDirectPresentFn>,
    ) {
        self.vulkan_probe_override = probe;
        self.scene_direct_override = presenter;
    }

    fn scene_direct_backend_ready(&self) -> bool {
        #[cfg(test)]
        if self.scene_direct_override.is_some() {
            return true;
        }
        ffi::vulkan_scene_direct_ready()
    }

    /// Install or clear an optional ArkTS/host permission callback bridge (`SPEC-V6-04-R6`).
    pub fn set_permission_bridge(
        &mut self,
        bridge: Option<std::sync::Arc<dyn crate::shell::OsPermissionBridge>>,
    ) {
        self.permission_bridge.set(bridge);
    }

    /// 返回当前设备形态。
    #[must_use]
    pub const fn form_factor(&self) -> HarmonyFormFactor {
        self.form_factor
    }

    /// 返回鸿蒙 VSync 驱动只读引用（`SPEC-V4-01-R4`）。
    #[must_use]
    pub const fn vsync_driver(&self) -> &crate::harmonyos::OhosVsyncDriver {
        &self.vsync
    }

    /// 返回鸿蒙 VSync 驱动可变引用（`SPEC-V4-01-R4`）。
    pub fn vsync_driver_mut(&mut self) -> &mut crate::harmonyos::OhosVsyncDriver {
        &mut self.vsync
    }

    /// Most recent monotonic VSync timestamp observed during `poll()`.
    #[must_use]
    pub const fn last_vsync_ns(&self) -> Option<u64> {
        self.last_vsync_ns
    }

    /// 返回最近活跃窗口的表面适配器(无打开窗口时返回默认适配器)。
    #[must_use]
    pub fn adapter(&self) -> &HarmonySurfaceAdapter {
        self.last_window
            .and_then(|id| self.adapters.get(&id.0))
            .unwrap_or(&self.default_adapter)
    }

    /// 返回指定窗口的表面适配器。
    #[must_use]
    pub fn window_adapter(&self, window: WindowId) -> Option<&HarmonySurfaceAdapter> {
        self.adapters.get(&window.0)
    }

    /// 返回最近活跃窗口锁存的 Vulkan 探测资格状态(`VulkanDirect` 或回退 `NativeWindowCpu`)。
    ///
    /// 该值反映表面锁存的 `OH_Vulkan` 探测可用性,而非最近一次 `CpuPixels` 传输方式。
    #[must_use]
    pub fn present_path(&self) -> Option<OhosPresentPath> {
        self.adapter().active_present_path()
    }

    /// 更新 `Window.AvoidArea` 实时避让内边距(同步到默认模板与全部活跃窗口)。
    ///
    /// # Errors
    /// 内边距非法时返回 [`FormaError::InvalidOperation`]。
    pub fn set_avoid_area(
        &mut self,
        area_type: HarmonyAvoidAreaType,
        insets: HarmonySafeInsets,
    ) -> Result<(), FormaError> {
        self.default_adapter
            .avoid_area_mut()
            .set_area(area_type, insets)?;
        for adapter in self.adapters.values_mut() {
            adapter.avoid_area_mut().set_area(area_type, insets)?;
        }
        Ok(())
    }

    /// 将完成的 PC `2in1` 5 步沉浸式标题栏链应用到默认模板与全部活跃窗口避让区。
    ///
    /// # Errors
    /// 配置链未完成时返回 [`FormaError::InvalidOperation`]。
    pub fn apply_titlebar_chain(
        &mut self,
        chain: &ImmersiveTitlebarChain,
    ) -> Result<(), FormaError> {
        chain.apply_to_avoid_area(self.default_adapter.avoid_area_mut())?;
        for adapter in self.adapters.values_mut() {
            chain.apply_to_avoid_area(adapter.avoid_area_mut())?;
        }
        Ok(())
    }

    /// 挂接 `OH_ArkUI_SurfaceHolder` 宿主传入的安全不透明 `OHNativeWindow` 句柄。
    pub fn attach_window(&mut self, window: OpaqueWindowHandle) -> Result<(), FormaError> {
        if let Some(prev) = self.pending_window.replace(window)
            && prev != window
        {
            ffi::evict_vulkan_window_backend(prev);
        }
        Ok(())
    }

    /// Install or clear an optional host/test `OH_Pasteboard` bridge.
    pub fn set_clipboard_bridge(
        &mut self,
        bridge: Option<std::sync::Arc<dyn crate::harmonyos::pc_ffi::OhosClipboardBridge>>,
    ) {
        self.clipboard_bridge.set(bridge);
    }

    /// 读取 HarmonyOS 剪贴板富载荷（优先委托已挂接桥，否则经 `dlopen("libpasteboard.so")`）。
    ///
    /// # Errors
    /// 目标、权限或符号不可用时返回 [`FormaError::CapabilityDenied`]。
    pub fn read_clipboard_payload(&self) -> Result<forma_kernel::ClipboardPayload, FormaError> {
        crate::harmonyos::pc_ffi::read_pasteboard_payload_with(
            self.form_factor,
            self.clipboard_bridge.as_deref(),
        )
    }

    /// 写入 HarmonyOS 剪贴板富载荷（优先委托已挂接桥，否则经 `dlopen("libpasteboard.so")`）。
    ///
    /// # Errors
    /// 载荷非法返回 [`FormaError::InvalidOperation`]；未就绪或 `image_rgba` 返回 [`FormaError::CapabilityDenied`]。
    pub fn write_clipboard_payload(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::harmonyos::pc_ffi::write_pasteboard_payload_with(
            self.form_factor,
            payload,
            self.clipboard_bridge.as_deref(),
        )
    }

    /// 排空待消费跨窗口拖放事件（非 `Pc2In1` 形态恒空；`PENDING-HARDWARE-OHOS`）。
    pub fn drain_drag_drop_events(&mut self) -> Vec<forma_kernel::DragDropEvent> {
        let _ = crate::harmonyos::pc_ffi::validate_udmf_drag_allowed(self.form_factor);
        Vec::new()
    }

    /// 宿主投递 KeyCode:未知键返回 `None` 并安全忽略(严禁误发 `Escape`)。
    pub fn push_key_code(&mut self, id: WindowId, key_code: i32, shift: bool) {
        if let Some(mapping) = map_harmonyos_key_full(key_code) {
            let modifiers = if shift {
                KeyModifiers::from_bits(KeyModifiers::SHIFT)
            } else {
                KeyModifiers::default()
            };
            push_bounded(
                &mut self.pending_extended_keys,
                forma_runtime::ExtendedEngineInput::Key {
                    key: mapping.key.map(NativeKey::to_kernel),
                    key_name: Some(mapping.key_name),
                    modifiers,
                    pressed: true,
                    source: forma_kernel::InputSource::Human,
                },
            );
            if let Some(key) = mapping.key {
                self.core
                    .push_native(NativeEvent::KeyPressed { id, key, shift });
            }
        }
    }

    /// 宿主投递携带完整 4 位修饰键与按下/抬起状态的桌面按键(`Pc2In1` 快捷键路径)。
    ///
    /// 未知键码仍记录修饰键快照供快捷组合检查,但不会伪造 `NativeKey::Escape`。
    pub fn push_key_with_modifiers(
        &mut self,
        id: WindowId,
        key_code: i32,
        modifiers: KeyModifiers,
        pressed: bool,
    ) {
        let mapping = map_harmonyos_key_full(key_code);
        let key = mapping.as_ref().and_then(|m| m.key);
        self.last_modifiers = modifiers;
        push_bounded(
            &mut self.pending_key_modifiers,
            (id, key, modifiers, pressed),
        );
        if let Some(mapped) = mapping {
            push_bounded(
                &mut self.pending_extended_keys,
                forma_runtime::ExtendedEngineInput::Key {
                    key: mapped.key.map(NativeKey::to_kernel),
                    key_name: Some(mapped.key_name),
                    modifiers,
                    pressed,
                    source: forma_kernel::InputSource::Human,
                },
            );
        }
        if let Some(key) = key {
            let shift = modifiers.contains(KeyModifiers::SHIFT);
            let event = if pressed {
                NativeEvent::KeyPressed { id, key, shift }
            } else {
                NativeEvent::KeyReleased { id, key, shift }
            };
            self.core.push_native(event);
        }
    }

    /// 宿主投递已提交的文本字符输入(通过 [`ShellEvent::TextInput`] 直达焦点输入框)。
    pub fn push_text_input(&mut self, id: WindowId, text: impl Into<String>) {
        let text = text.into();
        if !text.is_empty() {
            self.core.push_event(ShellEvent::TextInput { id, text });
        }
    }

    /// 宿主投递触控/指针按下事件。非有限坐标(`NaN`/`Inf`)直接丢弃。
    pub fn push_touch_down(&mut self, id: WindowId, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.core
            .push_native(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递无损多模态指针/触控/手写笔采样(`SPEC-V4-04-R1`)。
    pub fn push_pointer_sample(
        &mut self,
        id: WindowId,
        event_type: forma_kernel::EventType,
        sample: forma_kernel::PointerSample,
        modifiers: forma_kernel::Modifiers,
    ) {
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
        if !x.is_finite() || !y.is_finite() {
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
        key_code: i32,
        pressed: bool,
        modifiers: forma_kernel::Modifiers,
    ) {
        if let Some(mapping) = map_harmonyos_key_full(key_code) {
            push_bounded(
                &mut self.pending_extended_keys,
                forma_runtime::ExtendedEngineInput::Key {
                    key: mapping.key.map(NativeKey::to_kernel),
                    key_name: Some(mapping.key_name),
                    modifiers: modifiers.into(),
                    pressed,
                    source: forma_kernel::InputSource::Human,
                },
            );
            if let Some(key) = mapping.key {
                self.core.push_native(NativeEvent::Key {
                    id,
                    key,
                    pressed,
                    modifiers,
                });
            }
        }
    }

    /// 宿主投递多指触控批次（保留各触点 `pointer_id` 与压感 `pressure`，`SPEC-V6-03-R2`）。
    ///
    /// # Errors
    /// 批次为空、超出 `MAX_TOUCH_POINTS`、含非有限分量或非法 `kind` 时返回 [`FormaError::InvalidOperation`]。
    pub fn push_touch_batch(
        &mut self,
        id: WindowId,
        points: &[OhosTouchPoint],
    ) -> Result<(), FormaError> {
        let clean = self.input_queue.push_touch_batch(id.0, points)?;
        let modifiers = forma_kernel::Modifiers {
            shift: self.last_modifiers.contains(KeyModifiers::SHIFT),
            ctrl: self.last_modifiers.contains(KeyModifiers::CTRL),
            alt: self.last_modifiers.contains(KeyModifiers::ALT),
            meta: self.last_modifiers.contains(KeyModifiers::META),
        };
        for pt in clean {
            let event_type = match pt.kind {
                0 => forma_kernel::EventType::PointerDown,
                1 => forma_kernel::EventType::PointerMove,
                2 => forma_kernel::EventType::PointerUp,
                _ => {
                    self.core.push_native(NativeEvent::PointerCancel {
                        id,
                        pointer_id: pt.pointer_id,
                    });
                    continue;
                }
            };
            self.core.push_native(NativeEvent::Pointer {
                id,
                event_type,
                sample: forma_kernel::PointerSample {
                    pointer_id: pt.pointer_id,
                    kind: forma_kernel::PointerKind::Touch,
                    button: (pt.kind != 1).then_some(forma_kernel::MouseButton::Primary),
                    buttons_mask: u16::from(pt.kind == 0 || pt.kind == 1),
                    x: pt.x,
                    y: pt.y,
                    pressure: pt.pressure,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    twist: 0.0,
                },
                modifiers,
            });
        }
        Ok(())
    }

    /// 宿主投递双轴滚动/触控板 Axis 事件(`SPEC-V6-03-R2`)。非有限分量直接丢弃。
    pub fn push_axis(&mut self, id: WindowId, delta_x: f32, delta_y: f32) {
        if self.input_queue.push_axis(id.0, delta_x, delta_y) {
            self.push_wheel_2d(id, 0.0, 0.0, delta_x, delta_y);
        }
    }

    /// 宿主投递悬停状态变化事件(`SPEC-V6-03-R2`)。非有限坐标直接丢弃。
    pub fn push_hover(&mut self, id: WindowId, is_hover: bool, x: f32, y: f32) {
        if self.input_queue.push_hover(id.0, is_hover, x, y) && is_hover {
            self.push_pointer_moved(id, x, y);
        }
    }

    /// 取走累积的多指触控批次。
    pub fn take_touch_batches(&mut self) -> Vec<(WindowId, Vec<OhosTouchPoint>)> {
        self.input_queue
            .take_touch_batches()
            .into_iter()
            .map(|(w, pts)| (WindowId(w), pts))
            .collect()
    }

    /// 取走累积的双轴 Axis 事件。
    pub fn take_axis_events(&mut self) -> Vec<(WindowId, OhosAxisEvent)> {
        self.input_queue
            .take_axis_events()
            .into_iter()
            .map(|(w, ev)| (WindowId(w), ev))
            .collect()
    }

    /// 取走累积的悬停 Hover 事件。
    pub fn take_hover_events(&mut self) -> Vec<(WindowId, OhosHoverEvent)> {
        self.input_queue
            .take_hover_events()
            .into_iter()
            .map(|(w, ev)| (WindowId(w), ev))
            .collect()
    }

    /// 取走累积的携带 `key_name` 的扩展键盘事件。
    pub fn take_extended_key_events(&mut self) -> Vec<forma_runtime::ExtendedEngineInput> {
        std::mem::take(&mut self.pending_extended_keys)
    }

    /// 宿主投递带按键身份的鼠标/指针事件(`Primary`/`Secondary`/`Middle`/`Back`/`Forward`)。
    ///
    /// 仅主键同时映射至基础 [`NativeEvent`],次键等通过 [`Self::take_pointer_button_events`]
    /// 保持完整身份避免误触发左键点击。非有限坐标(`NaN`/`Inf`)直接丢弃。
    pub fn push_pointer_button(
        &mut self,
        id: WindowId,
        button: PointerButton,
        x: f32,
        y: f32,
        pressed: bool,
    ) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.last_pointer_button = Some(button);
        push_bounded(
            &mut self.pending_pointer_buttons,
            (id, button, x, y, pressed),
        );
        if button == PointerButton::Primary {
            let event = if pressed {
                NativeEvent::PointerPressed { id, x, y }
            } else {
                NativeEvent::PointerReleased { id, x, y }
            };
            self.core.push_native(event);
        }
    }

    /// 宿主投递触控/指针移动或悬停事件。非有限坐标(`NaN`/`Inf`)直接丢弃。
    pub fn push_pointer_moved(&mut self, id: WindowId, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.core
            .push_native(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递触控/指针抬起事件。非有限坐标(`NaN`/`Inf`)直接丢弃。
    pub fn push_touch_up(&mut self, id: WindowId, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.core
            .push_native(NativeEvent::PointerReleased { id, x, y });
    }

    /// 宿主投递滚轮事件(`Pc2In1` 键鼠滚动)。
    pub fn push_wheel(&mut self, id: WindowId, x: f32, y: f32, delta_y: f32) {
        if !x.is_finite() || !y.is_finite() || !delta_y.is_finite() {
            return;
        }
        self.core
            .push_native(NativeEvent::Wheel { id, x, y, delta_y });
    }

    /// 宿主投递双轴滚轮/触控板平移事件(`delta_x`, `delta_y`)。
    ///
    /// 双轴原始增量存入 [`Self::take_wheel_2d_events`];存在垂直分量(或双零)时同步投递
    /// 基础 [`NativeEvent::Wheel`] 兼容既有消费者。非有限坐标或增量(`NaN`/`Inf`)直接丢弃。
    pub fn push_wheel_2d(&mut self, id: WindowId, x: f32, y: f32, delta_x: f32, delta_y: f32) {
        if !x.is_finite() || !y.is_finite() || !delta_x.is_finite() || !delta_y.is_finite() {
            return;
        }
        push_bounded(&mut self.pending_wheel_2d, (id, x, y, delta_x, delta_y));
        if delta_y != 0.0 || delta_x == 0.0 {
            self.core
                .push_native(NativeEvent::Wheel { id, x, y, delta_y });
        }
    }

    /// 最近一次记录的完整修饰键位掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.last_modifiers
    }

    /// 最近一次记录的指针按键身份。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    /// 取走累积的带按键身份指针事件 `(window, button, x, y, pressed)`。
    pub fn take_pointer_button_events(&mut self) -> Vec<(WindowId, PointerButton, f32, f32, bool)> {
        std::mem::take(&mut self.pending_pointer_buttons)
    }

    /// 取走累积的带修饰键键盘事件 `(window, key, modifiers, pressed)`。
    pub fn take_key_modifier_events(
        &mut self,
    ) -> Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)> {
        std::mem::take(&mut self.pending_key_modifiers)
    }

    /// 取走累积的双轴滚轮事件 `(window, x, y, delta_x, delta_y)`。
    pub fn take_wheel_2d_events(&mut self) -> Vec<(WindowId, f32, f32, f32, f32)> {
        std::mem::take(&mut self.pending_wheel_2d)
    }

    /// 焦点变化(宿主回调):仅推 `FocusChanged`,不隐藏表面(确保 PC `2in1` 失焦窗口仍可正常渲染)。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 指定窗口进入可见态(对应 `OnSurfaceShow`):允许该窗口后续帧提交。
    ///
    /// # Errors
    /// 窗口不存在、已关闭或状态机非法时返回 [`FormaError::InvalidOperation`]。
    pub fn on_window_surface_shown(&mut self, window: WindowId) -> Result<(), FormaError> {
        self.adapters
            .get_mut(&window.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("鸿蒙 窗口 {window:?} 未打开或已销毁"),
            })?
            .on_surface_shown()
    }

    /// 指定窗口进入隐藏态(对应 `OnSurfaceHide`):仅暂停该窗口帧提交。
    ///
    /// # Errors
    /// 窗口不存在、已关闭或状态机非法时返回 [`FormaError::InvalidOperation`]。
    pub fn on_window_surface_hidden(&mut self, window: WindowId) -> Result<(), FormaError> {
        self.adapters
            .get_mut(&window.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("鸿蒙 窗口 {window:?} 未打开或已销毁"),
            })?
            .on_surface_hidden()
    }

    /// 最近活跃窗口进入可见态(对应 `OnSurfaceShow`):允许后续帧提交。
    ///
    /// # Errors
    /// 状态机尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_shown(&mut self) -> Result<(), FormaError> {
        self.active_adapter_mut().on_surface_shown()
    }

    /// 最近活跃窗口进入隐藏态(对应 `OnSurfaceHide`):暂停后续帧提交。
    ///
    /// # Errors
    /// 状态机尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_hidden(&mut self) -> Result<(), FormaError> {
        self.active_adapter_mut().on_surface_hidden()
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

    /// Applies an AccessKit v4 semantic update to the embedded `OhosAccessibilityBridge`
    /// (`Pc2In1` and `Mobile` share identical bridge semantics).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `bytes` is malformed.
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        self.ax_bridge.apply_accesskit_update(bytes).map(|_| ())
    }

    /// Returns owned snapshots of live HarmonyOS accessibility elements.
    #[must_use]
    pub fn accessibility_elements(&self) -> Vec<OhosA11yElement> {
        self.ax_bridge.elements()
    }

    /// Returns the currently focused accessibility element ID, if any.
    #[must_use]
    pub const fn accessibility_focus(&self) -> Option<u64> {
        self.ax_bridge.focus()
    }

    /// Queues a bounded reverse semantic action (validated against live nodes on drain).
    pub fn push_semantic_action(&mut self, raw_id: u64, action: AxAction) {
        while self.pending_a11y_actions.len() >= MAX_SIDE_QUEUE_EVENTS {
            let _ = self.pending_a11y_actions.pop_front();
        }
        self.pending_a11y_actions.push_back((raw_id, action));
    }

    /// Maps an ArkUI accessibility action code and queues it if supported.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown codes or missing `SET_TEXT` text.
    pub fn push_ohos_a11y_action(
        &mut self,
        element_id: i64,
        action_code: u32,
        text_arg: Option<String>,
    ) -> Result<bool, FormaError> {
        let mapped = self.map_a11y_action(element_id, action_code, text_arg)?;
        if let Some(action) = ohos_semantic_to_ax_action(mapped.action) {
            self.push_semantic_action(mapped.node_id, action);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Drains queued reverse semantic actions, filtering stale/unknown node IDs.
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        let live: Vec<u64> = self
            .ax_bridge
            .elements()
            .into_iter()
            .map(|e| e.element_id)
            .collect();
        self.pending_a11y_actions
            .drain(..)
            .filter_map(|(raw_id, action)| {
                crate::resolve_a11y_reverse_action(raw_id, &live, action)
            })
            .collect()
    }

    /// 按窗口独立调整视口尺寸(更新该窗口状态机与尺寸并仅推送该窗口的 [`ShellEvent::Resized`])。
    ///
    /// # Errors
    /// 窗口未知/已关闭或宽高为 0 时返回 [`FormaError::InvalidOperation`]。
    pub fn resize_window(
        &mut self,
        window: WindowId,
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        let adapter =
            self.adapters
                .get_mut(&window.0)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("鸿蒙 窗口 {window:?} 未打开或已销毁"),
                })?;
        adapter.on_surface_resized(width, height)?;
        let entry = self
            .core
            .get_mut(window)
            .filter(|w| w.open)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("鸿蒙 窗口 {window:?} 未打开或已关闭"),
            })?;
        entry.width = width;
        entry.height = height;
        let scale_factor = entry.scale_factor;
        self.core.push_event(ShellEvent::Resized {
            id: window,
            width,
            height,
            scale_factor,
        });
        Ok(())
    }

    /// 视口变化(兼容单窗旧回调):单窗场景走 [`SurfaceCore::resize_all`],多窗场景逐窗委派
    /// [`Self::resize_window`]。
    pub fn resize(&mut self, width: u32, height: u32) {
        if self.adapters.is_empty() {
            let _ = self.default_adapter.on_surface_resized(width, height);
            return;
        }
        if self.adapters.len() == 1 && self.core.len() == 1 {
            if let Some(adapter) = self.adapters.values_mut().next()
                && adapter.on_surface_resized(width, height).is_ok()
            {
                self.core.resize_all(width, height, |_| {});
            }
            return;
        }
        let ids: Vec<WindowId> = self.adapters.keys().copied().map(WindowId).collect();
        for id in ids {
            let _ = self.resize_window(id, width, height);
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    fn active_adapter_mut(&mut self) -> &mut HarmonySurfaceAdapter {
        if let Some(id) = self.last_window
            && let Some(adapter) = self.adapters.get_mut(&id.0)
        {
            return adapter;
        }
        &mut self.default_adapter
    }
}

impl Drop for HarmonyosSurface {
    fn drop(&mut self) {
        // Evict cached `wgpu::Surface` swapchains before the host destroys native windows.
        for (_, entry) in self.core.iter_mut() {
            if entry.open {
                entry.open = false;
                ffi::evict_vulkan_window_backend(entry.handle);
            }
        }
        if let Some(pending) = self.pending_window.take() {
            ffi::evict_vulkan_window_backend(pending);
        }
    }
}

impl Default for HarmonyosSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::shell::OsShell for HarmonyosSurface {
    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        let label = match self.form_factor {
            HarmonyFormFactor::Pc2In1 => "HarmonyOS PC",
            HarmonyFormFactor::Mobile => "HarmonyOS Mobile",
        };
        crate::shell::query_permission_via_bridge(self.permission_bridge.as_deref(), label, kind)
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        let label = match self.form_factor {
            HarmonyFormFactor::Pc2In1 => "HarmonyOS PC",
            HarmonyFormFactor::Mobile => "HarmonyOS Mobile",
        };
        crate::shell::request_permission_via_bridge(self.permission_bridge.as_deref(), label, kind)
    }

    /// Forwarded from `UIAbility.onNewWant` / `want.uri`.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        self.pending_shell_events.drain(..).collect()
    }
}

impl Surface for HarmonyosSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let Some(pending) = self.pending_window.take() else {
            return Err(FormaError::InvalidOperation {
                reason: "鸿蒙后端需先 attach_window(OpaqueWindowHandle)".to_owned(),
            });
        };
        let mut adapter = HarmonySurfaceAdapter::new();
        *adapter.avoid_area_mut() = *self.default_adapter.avoid_area();
        let _ = adapter.on_surface_created_with_probe(
            spec.width,
            spec.height,
            pending.addr() as u64,
            |ptr| {
                #[cfg(test)]
                if let Some(f) = &self.vulkan_probe_override {
                    return f(ptr);
                }
                ffi::probe_vulkan_ohos_surface(ptr)
            },
        )?;
        adapter.on_surface_shown()?;
        let id = self.core.insert_window(pending, spec, true);
        self.adapters.insert(id.0, adapter);
        self.last_window = Some(id);
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        use crate::VsyncDriver;

        if let Some(ts) = self.vsync_driver_mut().poll_tick_ns() {
            self.last_vsync_ns = Some(ts);
        }
        // Async and guarded by `request_in_flight` in `OhosVsyncDriver`.
        self.vsync_driver_mut().request_next_tick();
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(entry) = self.core.close_window_checked(id, "鸿蒙")? {
            ffi::evict_vulkan_window_backend(entry.handle);
            if let Some(mut adapter) = self.adapters.remove(&id.0) {
                adapter.on_surface_destroyed();
            }
            if self.last_window == Some(id) {
                self.last_window = self.adapters.keys().next_back().copied().map(WindowId);
            }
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

    fn supports_scene_direct(&self) -> bool {
        if !self.scene_direct_backend_ready() {
            return false;
        }
        let mut saw_open = false;
        let all_vulkan = self.adapters.iter().all(|(id, adapter)| {
            if !self.core.is_open(WindowId(*id)) {
                return true;
            }
            saw_open = true;
            adapter.active_present_path() == Some(OhosPresentPath::VulkanDirect)
        });
        saw_open && all_vulkan
    }

    fn register_font_bytes(
        &mut self,
        font_id: u64,
        bytes: std::sync::Arc<[u8]>,
    ) -> Result<(), FormaError> {
        crate::harmonyos::stage::validate_ohos_font_registration(font_id, &bytes)?;
        for (_, entry) in self.core.iter_mut() {
            if entry.open {
                ffi::register_vulkan_window_font(entry.handle, font_id, &bytes)?;
            }
        }
        self.registered_fonts.insert(font_id, bytes);
        Ok(())
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let native_window = self.core.open_handle(window, "鸿蒙")?;
        #[cfg(test)]
        let probe_override = self.vulkan_probe_override.as_ref();
        #[cfg(test)]
        let present_override = self.scene_direct_override.as_ref();
        let registered_fonts = &self.registered_fonts;
        let adapter =
            self.adapters
                .get_mut(&window.0)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("鸿蒙 窗口 {window:?} 缺少表面适配器"),
                })?;
        let probe_fn = |ptr: u64| {
            #[cfg(test)]
            if let Some(f) = probe_override {
                return f(ptr);
            }
            ffi::probe_vulkan_ohos_surface(ptr)
        };
        let (pixels, damage) = match frame {
            PresentFrame::SceneDirect {
                scene,
                damage,
                viewport,
                scale_factor,
            } => {
                let (phys_w, phys_h) = checked_scene_direct_size(viewport, scale_factor)?;
                let (plan_damage, _) = sanitize_damage_pair(&damage, phys_w, phys_h);
                let present_fn = |ptr: u64, decision: &PresentDecision| {
                    #[cfg(test)]
                    if let Some(f) = present_override {
                        return f(
                            native_window,
                            &scene,
                            decision,
                            (phys_w, phys_h),
                            scale_factor,
                        );
                    }
                    let _ = ptr;
                    ffi::present_vulkan_scene_direct(
                        native_window,
                        &scene,
                        decision,
                        (phys_w, phys_h),
                        scale_factor,
                        registered_fonts,
                    )
                };
                return adapter.dispatch_scene_direct_with(
                    native_window.addr() as u64,
                    (phys_w, phys_h),
                    &plan_damage,
                    probe_fn,
                    present_fn,
                );
            }
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
        };
        if adapter.holder().can_present()
            && adapter.active_present_path() == Some(OhosPresentPath::VulkanDirect)
            && let Err(err) = probe_fn(native_window.addr() as u64)
        {
            adapter.fallback_to_cpu(err.to_string());
        }
        ffi::evict_vulkan_window_backend(native_window);
        let (plan_damage, clamped) = sanitize_damage_pair(&damage, pixels.width, pixels.height);
        let decision = adapter.plan_present((pixels.width, pixels.height), &plan_damage);
        let flush_damage = match decision {
            PresentDecision::Skip => return Ok(PresentOutcome::SkippedStatic),
            PresentDecision::Full => None,
            PresentDecision::Partial(_) => {
                if clamped.is_empty() {
                    return Ok(PresentOutcome::SkippedStatic);
                }
                Some(clamped.as_slice())
            }
        };
        let stats = ffi::flush_frame(native_window, &pixels, flush_damage, FENCE_WAIT_TIMEOUT_MS)?;
        if stats.skipped {
            Ok(PresentOutcome::SkippedStatic)
        } else if stats.rect_count > 0 {
            Ok(PresentOutcome::PresentedPartial {
                rects: u32::try_from(stats.rect_count).unwrap_or(u32::MAX),
            })
        } else {
            Ok(PresentOutcome::PresentedFull)
        }
    }
}

#[cfg(all(test, target_os = "linux", target_env = "ohos"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::{PixelBuffer, RecordedSceneFrame};

    use super::*;
    use crate::harmonyos::ime_a11y::{OhosSemanticAction, a11y_action_code};
    use crate::harmonyos::keymap::KEYCODE_ENTER;

    fn dummy_window() -> OpaqueWindowHandle {
        OpaqueWindowHandle::from_raw_addr(0x2000).unwrap()
    }

    fn test_frame(width: u32, height: u32) -> PresentFrame {
        PresentFrame::CpuPixels {
            pixels: Arc::new(PixelBuffer {
                width,
                height,
                rgba: vec![0x33; (width * height * 4) as usize],
            }),
            damage: Vec::new(),
        }
    }

    #[test]
    fn harmonyos_surface_capabilities_honest_for_both_form_factors() {
        let mobile = HarmonyosSurface::new();
        assert_eq!(mobile.form_factor(), HarmonyFormFactor::Mobile);
        assert_eq!(
            mobile.capabilities(),
            PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::SAFE_AREA
        );
        assert_eq!(mobile.present_path(), None);
        assert!(
            !mobile
                .capabilities()
                .contains(PlatformCapabilities::MULTI_WINDOW)
        );
        assert!(
            !mobile
                .capabilities()
                .contains(PlatformCapabilities::WINDOW_DECOR)
        );
        assert!(
            !mobile
                .capabilities()
                .contains(PlatformCapabilities::MOUSE_POINTER)
        );
        assert!(
            !mobile
                .capabilities()
                .contains(PlatformCapabilities::UDMF_DRAG_DROP)
        );
        assert!(format!("{mobile:?}").contains("HarmonyosSurface"));

        let pc = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        assert_eq!(pc.form_factor(), HarmonyFormFactor::Pc2In1);
        assert_ne!(mobile.capabilities(), pc.capabilities());
        assert_eq!(
            pc.capabilities(),
            PlatformCapabilities::PRESENT_PIXELS
                | PlatformCapabilities::SAFE_AREA
                | PlatformCapabilities::MULTI_WINDOW
                | PlatformCapabilities::WINDOW_DECOR
                | PlatformCapabilities::MOUSE_POINTER
        );
        assert!(pc.capabilities().contains(PlatformCapabilities::SAFE_AREA));
        assert!(
            !pc.capabilities()
                .contains(PlatformCapabilities::UDMF_DRAG_DROP)
        );
    }

    #[test]
    fn harmonyos_surface_open_requires_attached_window() {
        let mut surface = HarmonyosSurface::new();
        assert!(matches!(
            surface.open(&WindowSpec::new("ohos", 400, 800)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn harmonyos_surface_unknown_window_close_and_query_guards() {
        let mut surface = HarmonyosSurface::new();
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
    }

    #[test]
    fn harmonyos_surface_lifecycle_hide_skip_and_close_idempotent() {
        let mut surface = HarmonyosSurface::new();
        #[cfg(feature = "gpu")]
        surface.set_vulkan_hooks(
            Some(Arc::new(|_| {
                Err(FormaError::InvalidOperation {
                    reason: "dummy handle in unit test".to_owned(),
                })
            })),
            None,
        );
        let minimal_sfnt: Arc<[u8]> =
            Arc::from(*b"\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        assert!(matches!(
            surface.register_font_bytes(0, Arc::clone(&minimal_sfnt)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.register_font_bytes(1, Arc::from([])),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.register_font_bytes(1, Arc::from([1u8, 2, 3, 4])),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.register_font_bytes(
                1,
                Arc::from(*b"\x00\x01\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00"),
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(
            surface.registered_fonts.is_empty(),
            "rejected font bytes must not mutate registered_fonts"
        );
        surface.register_font_bytes(1, minimal_sfnt).unwrap();
        assert_eq!(surface.registered_fonts.len(), 1);
        surface.attach_window(dummy_window()).unwrap();
        let id = surface.open(&WindowSpec::new("ohos", 400, 800)).unwrap();
        assert!(matches!(
            surface.present_path(),
            Some(OhosPresentPath::VulkanDirect | OhosPresentPath::NativeWindowCpu)
        ));
        assert_eq!(surface.poll(), vec![ShellEvent::Opened { id }]);

        // Hidden state skips present before invoking `ffi::flush_frame`.
        surface.on_surface_hidden().unwrap();
        let skipped = surface.present_frame(id, test_frame(4, 4)).unwrap();
        assert_eq!(skipped, PresentOutcome::SkippedStatic);

        surface.on_surface_shown().unwrap();
        assert!(matches!(
            surface.present_frame(
                id,
                PresentFrame::SceneDirect {
                    scene: Arc::new(RecordedSceneFrame {
                        frame_index: 0,
                        items: Vec::new(),
                    }),
                    damage: Vec::new(),
                    viewport: Size {
                        width: 400.0,
                        height: 800.0,
                    },
                    scale_factor: 1.0,
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(
            surface.present_path(),
            Some(OhosPresentPath::NativeWindowCpu)
        );
        assert!(surface.adapter().last_vulkan_error().is_some());

        surface.resize(800, 400);
        assert!(matches!(
            surface.poll().as_slice(),
            [ShellEvent::Resized {
                id: ev_id,
                width: 800,
                height: 400,
                ..
            }] if *ev_id == id
        ));

        surface.close(id).unwrap();
        assert!(!surface.is_open(id));
        // Repeated close on an already-closed known window is idempotent.
        surface.close(id).unwrap();
        assert!(matches!(
            surface.on_surface_shown(),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.on_surface_hidden(),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn harmonyos_surface_events_avoid_area_and_a11y_action_guards() {
        let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        surface
            .set_avoid_area(
                HarmonyAvoidAreaType::System,
                HarmonySafeInsets {
                    top: 32.0,
                    right: 0.0,
                    bottom: 16.0,
                    left: 0.0,
                },
            )
            .unwrap();
        assert!(matches!(
            surface.set_avoid_area(
                HarmonyAvoidAreaType::System,
                HarmonySafeInsets {
                    top: f32::NAN,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                },
            ),
            Err(FormaError::InvalidOperation { .. })
        ));

        let id = WindowId(1);
        surface.push_key_code(id, 999_999, false);
        surface.push_key_code(id, KEYCODE_ENTER, false);
        surface.push_touch_down(id, 1.0, 2.0);
        surface.push_pointer_moved(id, 3.0, 4.0);
        surface.push_touch_up(id, 5.0, 6.0);
        surface.push_wheel(id, 7.0, 8.0, -12.0);
        assert_eq!(
            surface.take_native_events(),
            vec![
                NativeEvent::KeyPressed {
                    id,
                    key: NativeKey::Enter,
                    shift: false,
                },
                NativeEvent::PointerPressed { id, x: 1.0, y: 2.0 },
                NativeEvent::PointerMoved { id, x: 3.0, y: 4.0 },
                NativeEvent::PointerReleased { id, x: 5.0, y: 6.0 },
                NativeEvent::Wheel {
                    id,
                    x: 7.0,
                    y: 8.0,
                    delta_y: -12.0,
                },
            ]
        );

        let action = surface
            .map_a11y_action(7, a11y_action_code::CLICK, None)
            .unwrap();
        assert_eq!(action.node_id, 7);
        assert_eq!(action.action, OhosSemanticAction::Press);
        assert!(matches!(
            surface.map_a11y_action(7, a11y_action_code::SET_TEXT, None),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.map_a11y_action(7, 0xBEEF, None),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn harmonyos_multi_window_isolates_resize_hide_and_close_per_window() {
        let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        let h1 = OpaqueWindowHandle::from_raw_addr(0x3000).unwrap();
        let h2 = OpaqueWindowHandle::from_raw_addr(0x4000).unwrap();

        surface.attach_window(h1).unwrap();
        let w1 = surface.open(&WindowSpec::new("win-1", 800, 600)).unwrap();
        surface.attach_window(h2).unwrap();
        let w2 = surface.open(&WindowSpec::new("win-2", 1280, 720)).unwrap();
        assert_ne!(w1, w2);
        let _ = surface.poll();

        // Resizing w1 must not touch w2.
        surface.resize_window(w1, 1024, 768).unwrap();
        assert!(surface.resize_window(w1, 0, 768).is_err());
        assert_eq!(
            Surface::size(&surface, w1),
            Some(Size {
                width: 1024.0,
                height: 768.0,
            })
        );
        assert_eq!(
            Surface::size(&surface, w2),
            Some(Size {
                width: 1280.0,
                height: 720.0,
            })
        );
        assert_eq!(
            surface.window_adapter(w1).unwrap().holder().surface_size(),
            Some((1024, 768))
        );
        assert_eq!(
            surface.window_adapter(w2).unwrap().holder().surface_size(),
            Some((1280, 720))
        );
        assert_eq!(
            surface.poll(),
            vec![ShellEvent::Resized {
                id: w1,
                width: 1024,
                height: 768,
                scale_factor: 1.0,
            }]
        );

        // Hiding w1 skips only w1; w2 remains presentable.
        surface.on_window_surface_hidden(w1).unwrap();
        assert_eq!(
            surface.present_frame(w1, test_frame(4, 4)).unwrap(),
            PresentOutcome::SkippedStatic
        );
        assert!(surface.window_adapter(w2).unwrap().holder().can_present());

        let w2_path = surface.window_adapter(w2).unwrap().active_present_path();
        assert!(matches!(
            w2_path,
            Some(OhosPresentPath::VulkanDirect | OhosPresentPath::NativeWindowCpu)
        ));
        // Closing w1 must not destroy w2's adapter or present path.
        surface.close(w1).unwrap();
        assert!(!surface.is_open(w1));
        assert!(surface.window_adapter(w1).is_none());
        assert!(surface.resize_window(w1, 640, 480).is_err());
        assert!(surface.is_open(w2));
        assert_eq!(surface.present_path(), w2_path);
        assert!(surface.window_adapter(w2).unwrap().holder().can_present());
    }

    #[test]
    fn harmonyos_desktop_inputs_preserve_modifiers_text_buttons_and_wheel_2d() {
        let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        let id = WindowId(42);
        let ctrl_shift = KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::SHIFT);

        surface.push_key_with_modifiers(id, KEYCODE_ENTER, ctrl_shift, true);
        surface.push_key_with_modifiers(id, 999_999, ctrl_shift, false);
        assert_eq!(surface.last_modifiers(), ctrl_shift);
        assert_eq!(
            surface.take_key_modifier_events(),
            vec![
                (id, Some(NativeKey::Enter), ctrl_shift, true),
                (id, None, ctrl_shift, false),
            ]
        );

        surface.push_text_input(id, "");
        surface.push_text_input(id, "鸿蒙");
        assert_eq!(
            surface.poll(),
            vec![ShellEvent::TextInput {
                id,
                text: "鸿蒙".to_owned(),
            }]
        );

        surface.push_pointer_button(id, PointerButton::Secondary, 10.0, 20.0, true);
        surface.push_pointer_button(id, PointerButton::Primary, 30.0, 40.0, true);
        assert_eq!(surface.last_pointer_button(), Some(PointerButton::Primary));
        assert_eq!(
            surface.take_pointer_button_events(),
            vec![
                (id, PointerButton::Secondary, 10.0, 20.0, true),
                (id, PointerButton::Primary, 30.0, 40.0, true),
            ]
        );

        surface.push_wheel_2d(id, 5.0, 6.0, 12.0, 0.0);
        surface.push_wheel_2d(id, 5.0, 6.0, -3.0, 24.0);
        assert_eq!(
            surface.take_wheel_2d_events(),
            vec![(id, 5.0, 6.0, 12.0, 0.0), (id, 5.0, 6.0, -3.0, 24.0)]
        );
        // Only Primary button and vertical/zero wheel enter the legacy NativeEvent stream.
        assert_eq!(
            surface.take_native_events(),
            vec![
                NativeEvent::KeyPressed {
                    id,
                    key: NativeKey::Enter,
                    shift: true,
                },
                NativeEvent::PointerPressed {
                    id,
                    x: 30.0,
                    y: 40.0,
                },
                NativeEvent::Wheel {
                    id,
                    x: 5.0,
                    y: 6.0,
                    delta_y: 24.0,
                },
            ]
        );
    }

    #[test]
    fn harmonyos_side_queues_bound_at_256_fifo_and_drop_non_finite_wheel() {
        let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        let id = WindowId(7);
        let mods = KeyModifiers::from_bits(KeyModifiers::CTRL);

        for i in 0..300u32 {
            let pressed = (i % 2) == 0;
            surface.push_key_with_modifiers(id, KEYCODE_ENTER, mods, pressed);
            surface.push_pointer_button(id, PointerButton::Secondary, i as f32, 1.0, pressed);
            surface.push_wheel_2d(id, 2.0, 3.0, i as f32, -(i as f32));
        }

        let keys = surface.take_key_modifier_events();
        assert_eq!(keys.len(), 256);
        assert_eq!(
            keys.first().copied(),
            Some((id, Some(NativeKey::Enter), mods, true))
        );
        assert_eq!(
            keys.last().copied(),
            Some((id, Some(NativeKey::Enter), mods, false))
        );
        // Verify FIFO drop count (300 - 256 = 44): index 44 is even (pressed=true), index 45 is odd (false).
        assert_eq!(keys[1], (id, Some(NativeKey::Enter), mods, false));

        let buttons = surface.take_pointer_button_events();
        assert_eq!(buttons.len(), 256);
        assert_eq!(
            buttons.first().copied(),
            Some((id, PointerButton::Secondary, 44.0, 1.0, true))
        );
        assert_eq!(
            buttons.last().copied(),
            Some((id, PointerButton::Secondary, 299.0, 1.0, false))
        );

        let wheels = surface.take_wheel_2d_events();
        assert_eq!(wheels.len(), 256);
        assert_eq!(wheels.first().copied(), Some((id, 2.0, 3.0, 44.0, -44.0)));
        assert_eq!(wheels.last().copied(), Some((id, 2.0, 3.0, 299.0, -299.0)));

        let _ = surface.take_native_events();
        for (dx, dy) in [
            (f32::NAN, 0.0),
            (0.0, f32::NAN),
            (f32::INFINITY, 1.0),
            (1.0, f32::NEG_INFINITY),
            (f32::INFINITY, f32::NAN),
        ] {
            surface.push_wheel_2d(id, 1.0, 1.0, dx, dy);
        }
        for (x, y) in [
            (f32::NAN, 1.0),
            (1.0, f32::NAN),
            (f32::INFINITY, 1.0),
            (1.0, f32::NEG_INFINITY),
        ] {
            surface.push_wheel_2d(id, x, y, 0.0, 1.0);
            surface.push_wheel(id, x, y, 1.0);
        }
        surface.push_wheel(id, 1.0, 1.0, f32::NAN);
        surface.push_wheel(id, 1.0, 1.0, f32::INFINITY);
        surface.push_wheel(id, 1.0, 1.0, f32::NEG_INFINITY);
        assert!(surface.take_wheel_2d_events().is_empty());
        assert!(surface.take_native_events().is_empty());
    }

    #[test]
    fn harmonyos_pointer_and_touch_events_drop_non_finite_coordinates() {
        let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        let id = WindowId(11);
        let non_finite_coords = [
            (f32::NAN, 1.0),
            (1.0, f32::NAN),
            (f32::INFINITY, 1.0),
            (1.0, f32::INFINITY),
            (f32::NEG_INFINITY, 1.0),
            (1.0, f32::NEG_INFINITY),
            (f32::NAN, f32::INFINITY),
        ];

        for (x, y) in non_finite_coords {
            surface.push_touch_down(id, x, y);
            surface.push_pointer_button(id, PointerButton::Primary, x, y, true);
            surface.push_pointer_button(id, PointerButton::Primary, x, y, false);
            surface.push_pointer_button(id, PointerButton::Secondary, x, y, true);
            surface.push_pointer_moved(id, x, y);
            surface.push_touch_up(id, x, y);
        }
        assert_eq!(surface.last_pointer_button(), None);
        assert!(surface.take_pointer_button_events().is_empty());
        assert!(surface.take_native_events().is_empty());

        // Seed last_pointer_button with a finite event and confirm later non-finite inputs leave it intact.
        surface.push_pointer_button(id, PointerButton::Secondary, 10.0, 20.0, true);
        for (x, y) in non_finite_coords {
            surface.push_pointer_button(id, PointerButton::Primary, x, y, true);
        }
        assert_eq!(
            surface.last_pointer_button(),
            Some(PointerButton::Secondary)
        );
        assert_eq!(
            surface.take_pointer_button_events(),
            vec![(id, PointerButton::Secondary, 10.0, 20.0, true)]
        );
        assert!(surface.take_native_events().is_empty());

        surface.push_touch_down(id, 1.5, 2.5);
        surface.push_pointer_button(id, PointerButton::Primary, 3.5, 4.5, true);
        surface.push_pointer_moved(id, 5.5, 6.5);
        surface.push_touch_up(id, 7.5, 8.5);
        surface.push_pointer_button(id, PointerButton::Primary, 9.5, 10.5, false);
        assert_eq!(surface.last_pointer_button(), Some(PointerButton::Primary));
        assert_eq!(
            surface.take_pointer_button_events(),
            vec![
                (id, PointerButton::Primary, 3.5, 4.5, true),
                (id, PointerButton::Primary, 9.5, 10.5, false),
            ]
        );
        assert_eq!(
            surface.take_native_events(),
            vec![
                NativeEvent::PointerPressed { id, x: 1.5, y: 2.5 },
                NativeEvent::PointerPressed { id, x: 3.5, y: 4.5 },
                NativeEvent::PointerMoved { id, x: 5.5, y: 6.5 },
                NativeEvent::PointerReleased { id, x: 7.5, y: 8.5 },
                NativeEvent::PointerReleased {
                    id,
                    x: 9.5,
                    y: 10.5,
                },
            ]
        );
    }

    #[test]
    fn ohos_vsync_driver_new_reports_valid_refresh_hz() {
        use crate::VsyncDriver;

        let driver = crate::harmonyos::OhosVsyncDriver::new();
        assert!(driver.target_refresh_hz().is_finite() && driver.target_refresh_hz() > 0.0);
    }

    #[test]
    fn harmonyos_mobile_and_pc_deny_cursor_honestly() {
        let mut mobile = HarmonyosSurface::new();
        let mut pc = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        for surface in [&mut mobile, &mut pc] {
            assert!(
                !surface
                    .capabilities()
                    .contains(PlatformCapabilities::CURSOR)
            );
            assert!(matches!(
                surface.set_cursor(WindowId(1), forma_kernel::CursorIcon::Pointer),
                Err(FormaError::CapabilityDenied { ref extension, .. }) if extension == "cursor"
            ));
        }
    }

    fn test_scene_direct_frame(viewport: Size<f32>, scale_factor: f32) -> PresentFrame {
        PresentFrame::SceneDirect {
            scene: Arc::new(RecordedSceneFrame {
                frame_index: 0,
                items: Vec::new(),
            }),
            damage: Vec::new(),
            viewport,
            scale_factor,
        }
    }

    /// Verifies only the `HarmonySurfaceAdapter` dispatch/fallback contract with mock closures.
    ///
    /// Does NOT exercise real hardware `VK_OHOS_surface` swapchain presentation (`FG-16`).
    #[test]
    fn harmonyos_surface_scene_direct_dispatch_contract_with_mock_hook() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let probe_calls = Arc::new(AtomicUsize::new(0));
        let present_calls = Arc::new(AtomicUsize::new(0));
        let probe_counter = Arc::clone(&probe_calls);
        let present_counter = Arc::clone(&present_calls);

        let mut surface = HarmonyosSurface::new();
        surface.set_vulkan_hooks(
            Some(Arc::new(move |_| {
                probe_counter.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })),
            Some(Arc::new(move |_, _, _, _, _| {
                present_counter.fetch_add(1, Ordering::SeqCst);
                Ok(PresentOutcome::PresentedFull)
            })),
        );
        surface.attach_window(dummy_window()).unwrap();
        let id = surface.open(&WindowSpec::new("ohos", 400, 800)).unwrap();
        assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
        assert!(surface.supports_scene_direct());

        let outcome = surface
            .present_frame(
                id,
                test_scene_direct_frame(
                    Size {
                        width: 400.0,
                        height: 800.0,
                    },
                    1.0,
                ),
            )
            .unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert_eq!(probe_calls.load(Ordering::SeqCst), 2);
        assert_eq!(present_calls.load(Ordering::SeqCst), 1);
        assert_eq!(surface.present_path(), Some(OhosPresentPath::VulkanDirect));
    }

    #[test]
    fn harmonyos_surface_scene_direct_unavailable_and_context_loss_fallback() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let present_calls = Arc::new(AtomicUsize::new(0));
        let present_counter = Arc::clone(&present_calls);

        let mut unavailable = HarmonyosSurface::new();
        unavailable.set_vulkan_hooks(
            Some(Arc::new(|_| {
                Err(FormaError::InvalidOperation {
                    reason: "VK_OHOS_surface missing".to_owned(),
                })
            })),
            Some(Arc::new(move |_, _, _, _, _| {
                present_counter.fetch_add(1, Ordering::SeqCst);
                Ok(PresentOutcome::PresentedFull)
            })),
        );
        unavailable.attach_window(dummy_window()).unwrap();
        let id = unavailable
            .open(&WindowSpec::new("ohos", 400, 800))
            .unwrap();
        assert_eq!(
            unavailable.present_path(),
            Some(OhosPresentPath::NativeWindowCpu)
        );
        assert!(!unavailable.supports_scene_direct());
        let err = unavailable
            .present_frame(
                id,
                test_scene_direct_frame(
                    Size {
                        width: 400.0,
                        height: 800.0,
                    },
                    1.0,
                ),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::CapabilityDenied { ref reason, .. } if reason.contains("VK_OHOS_surface missing")
        ));
        assert_eq!(present_calls.load(Ordering::SeqCst), 0);

        let mut lost = HarmonyosSurface::new();
        lost.set_vulkan_hooks(
            Some(Arc::new(|_| Ok(()))),
            Some(Arc::new(|_, _, _, _, _| {
                Err(FormaError::InvalidOperation {
                    reason: "VK_ERROR_DEVICE_LOST".to_owned(),
                })
            })),
        );
        lost.attach_window(dummy_window()).unwrap();
        let lost_id = lost.open(&WindowSpec::new("ohos", 400, 800)).unwrap();
        assert!(lost.supports_scene_direct());
        let err = lost
            .present_frame(
                lost_id,
                test_scene_direct_frame(
                    Size {
                        width: 400.0,
                        height: 800.0,
                    },
                    1.0,
                ),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::CapabilityDenied { ref reason, .. } if reason.contains("VK_ERROR_DEVICE_LOST")
        ));
        assert_eq!(lost.present_path(), Some(OhosPresentPath::NativeWindowCpu));
        assert!(!lost.supports_scene_direct());
    }

    #[test]
    fn harmonyos_surface_scene_direct_rejects_bad_viewport_and_closed_window() {
        let mut surface = HarmonyosSurface::new();
        surface.set_vulkan_hooks(
            Some(Arc::new(|_| Ok(()))),
            Some(Arc::new(|_, _, _, _, _| Ok(PresentOutcome::PresentedFull))),
        );
        surface.attach_window(dummy_window()).unwrap();
        let id = surface.open(&WindowSpec::new("ohos", 400, 800)).unwrap();

        for (viewport, scale_factor) in [
            (
                Size {
                    width: f32::NAN,
                    height: 800.0,
                },
                1.0,
            ),
            (
                Size {
                    width: 0.1,
                    height: 800.0,
                },
                1.0,
            ),
            (
                Size {
                    width: 400.0,
                    height: 800.0,
                },
                0.0,
            ),
        ] {
            assert!(matches!(
                surface.present_frame(id, test_scene_direct_frame(viewport, scale_factor)),
                Err(FormaError::InvalidOperation { .. })
            ));
        }
        assert_eq!(surface.present_path(), Some(OhosPresentPath::VulkanDirect));

        surface.close(id).unwrap();
        assert!(matches!(
            surface.present_frame(
                id,
                test_scene_direct_frame(
                    Size {
                        width: 400.0,
                        height: 800.0,
                    },
                    1.0,
                ),
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn surface_poll_drives_vsync_driver_mut_without_blocking() {
        let mut surface = HarmonyosSurface::new();
        let _ = surface.poll();
        let ts = surface.last_vsync_ns();
        assert!(ts.is_none_or(|v| v > 0));
    }

    #[test]
    fn harmonyos_surface_multi_touch_axis_hover_and_image_clipboard() {
        use std::sync::{Arc, Mutex};

        use forma_kernel::{ClipboardPayload, ImageBuffer};

        struct Bridge(Mutex<ClipboardPayload>);
        impl crate::harmonyos::pc_ffi::OhosClipboardBridge for Bridge {
            fn read_payload(&self) -> Result<ClipboardPayload, FormaError> {
                Ok(self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone())
            }
            fn write_payload(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
                *self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.clone();
                Ok(())
            }
        }

        let mut surface = HarmonyosSurface::with_form_factor(HarmonyFormFactor::Pc2In1);
        let id = WindowId(7);
        let pts = [
            OhosTouchPoint {
                pointer_id: 1,
                x: 12.0,
                y: 24.0,
                pressure: 1.4,
                kind: 0,
            },
            OhosTouchPoint {
                pointer_id: 5,
                x: 60.0,
                y: 80.0,
                pressure: -0.2,
                kind: 1,
            },
        ];
        surface.push_touch_batch(id, &pts).unwrap();
        let batches = surface.take_touch_batches();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].1[0].pointer_id, 1);
        assert_eq!(batches[0].1[0].pressure, 1.0);
        assert_eq!(batches[0].1[1].pointer_id, 5);
        assert_eq!(batches[0].1[1].pressure, 0.0);

        surface.push_axis(id, 4.0, -8.0);
        assert_eq!(
            surface.take_axis_events(),
            vec![(
                id,
                OhosAxisEvent {
                    delta_x: 4.0,
                    delta_y: -8.0
                }
            )]
        );
        surface.push_hover(id, true, 30.0, 40.0);
        assert_eq!(
            surface.take_hover_events(),
            vec![(
                id,
                OhosHoverEvent {
                    is_hover: true,
                    x: 30.0,
                    y: 40.0
                }
            )]
        );

        surface.push_key_code(id, crate::harmonyos::keymap::KEYCODE_A, false);
        let ext_keys = surface.take_extended_key_events();
        assert_eq!(ext_keys.len(), 1);
        assert!(matches!(
            &ext_keys[0],
            forma_runtime::ExtendedEngineInput::Key {
                key: None,
                key_name: Some(name),
                ..
            } if name == "a"
        ));

        surface.set_clipboard_bridge(Some(Arc::new(Bridge(Mutex::new(
            ClipboardPayload::default(),
        )))));
        let image = ImageBuffer::new(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        surface
            .write_clipboard_payload(&ClipboardPayload {
                image_rgba: Some(image.clone()),
                ..ClipboardPayload::default()
            })
            .unwrap();
        assert_eq!(
            surface.read_clipboard_payload().unwrap().image_rgba,
            Some(image)
        );
    }
}

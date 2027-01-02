//! Linux GTK4 桌面表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。

use std::time::Duration;

use forma_kernel::{FormaError, KeyModifiers, NodeId, PointerButton, TouchBatch};
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    AxAction, ImeCursorRect, PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget,
    ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::OpaqueWindowHandle;
use crate::common::blit::checked_packed_rgba_frame;
use crate::common::surface_core::SurfaceCore;

use crate::linux::ffi;
use crate::linux::keymap::{map_linux_key, translate_raw_event};

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// Linux 桌面平台表面(`Surface` + `PresentTarget`)。
pub struct LinuxSurface {
    core: SurfaceCore<ffi::GtkWindowHandles>,
    last_pointer: (f32, f32),
    last_modifiers: KeyModifiers,
    last_pointer_button: Option<PointerButton>,
    active_touches: TouchBatch,
    ime: crate::ImeBridgeState,
    pending_ax_actions: Vec<(NodeId, AxAction)>,
    pending_shell_events: std::collections::VecDeque<crate::shell::ShellEvent>,
    pending_window: Option<OpaqueWindowHandle>,
    initialized: bool,
}

impl std::fmt::Debug for LinuxSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxSurface")
            .field("windows", &self.core.len())
            .field("initialized", &self.initialized)
            .finish_non_exhaustive()
    }
}

impl LinuxSurface {
    /// 构造表面;可通过 [`Self::attach_window`] 挂接已有窗口,或直接 [`Surface::open`] 创建 GTK4 窗口。
    #[must_use]
    pub fn new() -> Self {
        crate::install_system_locale_provider();
        Self {
            core: SurfaceCore::new(),
            last_pointer: (0.0, 0.0),
            last_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            active_touches: TouchBatch::new(),
            ime: crate::ImeBridgeState::new(),
            pending_ax_actions: Vec::new(),
            pending_shell_events: std::collections::VecDeque::new(),
            pending_window: None,
            initialized: false,
        }
    }

    /// 宿主投递带完整 GDK 修饰位的按键。
    pub fn push_keyval_with_modifiers(&mut self, id: WindowId, keyval: u32, state: u32) {
        let modifiers = crate::linux::keymap::decode_gdk_modifiers(state);
        self.last_modifiers = modifiers;
        if let Some(key) = map_linux_key(keyval) {
            self.core.push_native(NativeEvent::KeyPressed {
                id,
                key,
                shift: modifiers.contains(KeyModifiers::SHIFT),
            });
        }
    }

    /// 宿主投递显式指针按键编号（3 = 右键）。
    pub fn push_pointer_button(&mut self, button: u32) {
        self.last_pointer_button = Some(crate::linux::keymap::map_linux_pointer_button(button));
    }

    /// 宿主更新有界多指触控快照（上限 10 点）。
    pub fn push_touch_batch(&mut self, batch: TouchBatch) {
        self.active_touches = batch;
    }

    /// 更新 `GtkIMContext` 候选窗光标矩形。
    pub fn update_ime_caret_rect(&mut self, rect: ImeCursorRect) {
        self.ime.set_cursor_rect(rect);
    }

    /// 注入 AT-SPI2 反向动作（忽略过期节点 ID）。
    pub fn handle_atspi_action(
        &mut self,
        node_id: u64,
        action_index: i32,
        live_nodes: &[u64],
    ) -> bool {
        let Some(action) = crate::linux::keymap::map_atspi_action(action_index) else {
            return false;
        };
        let Some(resolved) = crate::resolve_a11y_reverse_action(node_id, live_nodes, action) else {
            return false;
        };
        self.pending_ax_actions.push(resolved);
        true
    }

    /// 排空已确认有效的 AT-SPI2 反向语义动作。
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        core::mem::take(&mut self.pending_ax_actions)
    }

    /// 最近一次键盘事件修饰键位掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.last_modifiers
    }

    /// 最近一次指针按键。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    /// 最近一次多指触控快照。
    #[must_use]
    pub const fn active_touches(&self) -> TouchBatch {
        self.active_touches
    }

    /// 挂接宿主提供的安全不透明 `GtkWidget` 句柄。
    pub fn attach_window(&mut self, widget: OpaqueWindowHandle) -> Result<(), FormaError> {
        self.pending_window = Some(widget);
        Ok(())
    }

    /// 确保 GTK4 已初始化(幂等)。
    fn ensure_init(&mut self) {
        if !self.initialized {
            ffi::init_gtk();
            self.initialized = true;
        }
    }

    /// 推进一次非阻塞 GLib 事件迭代。
    pub fn pump_os(&mut self) {
        if !self.initialized {
            return;
        }
        ffi::drain_main_context();
        let mut closed = Vec::new();
        let mut resized = Vec::new();
        let mut native_out = Vec::new();
        for (id, entry) in self.core.iter_mut() {
            if !entry.open {
                continue;
            }
            for raw in entry.handle.drain_events() {
                if let Some(ev) = translate_raw_event(id, raw, &mut self.last_pointer) {
                    native_out.push(ev);
                }
            }
            if !entry.handle.is_visible() {
                entry.open = false;
                closed.push(id);
                continue;
            }
            let (w, h) = entry.handle.size();
            if w > 0 && h > 0 && (w as u32 != entry.width || h as u32 != entry.height) {
                entry.width = w as u32;
                entry.height = h as u32;
                resized.push(ShellEvent::Resized {
                    id,
                    width: entry.width,
                    height: entry.height,
                    scale_factor: entry.scale_factor,
                });
            }
        }
        for ev in native_out {
            self.core.push_native(ev);
        }
        for ev in resized {
            self.core.push_event(ev);
        }
        for id in closed {
            self.core.push_event(ShellEvent::CloseRequested { id });
        }
    }

    /// 宿主投递 GDK 键值:未知键返回 `None` 并安全忽略(严禁误发 `Escape`)。
    pub fn push_keyval(&mut self, id: WindowId, keyval: u32, shift: bool) {
        if let Some(key) = map_linux_key(keyval) {
            self.core
                .push_native(NativeEvent::KeyPressed { id, key, shift });
        }
    }

    /// 宿主投递指针按下事件。
    pub fn push_pointer_pressed(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递指针抬起事件。
    pub fn push_pointer_released(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerReleased { id, x, y });
    }

    /// 宿主投递指针移动/悬停事件。
    pub fn push_pointer_moved(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递滚轮事件。
    pub fn push_wheel(&mut self, id: WindowId, x: f32, y: f32, delta_y: f32) {
        self.core
            .push_native(NativeEvent::Wheel { id, x, y, delta_y });
    }

    /// 焦点变化(GTK focus 事件):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 视口变化(GTK configure 事件):更新尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.core.resize_all(width, height, |_| {});
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }
}

impl Default for LinuxSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::shell::OsShell for LinuxSurface {
    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            return crate::linux::portal::query_permission_status(kind);
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            Err(forma_runtime::capability_denied(
                "permissions",
                format!(
                    "Linux permission query requires linux-portal feature and session bus for {kind:?}"
                ),
            ))
        }
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        self.query_permission(kind)
    }

    /// Forwarded from Linux desktop URI launch / `GApplication::open`.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        self.pending_shell_events.drain(..).collect()
    }
}

impl Surface for LinuxSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        self.ensure_init();
        let handles = ffi::GtkWindowHandles::open(
            self.pending_window.take(),
            &spec.title,
            spec.width,
            spec.height,
        )?;
        Ok(self.core.insert_window(handles, spec, true))
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.pump_os();
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.core.close_window_checked(id, "Linux")? {
            window.handle.destroy();
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self.core.set_title_checked(id, title, "Linux")?;
        window.handle.set_title(title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "Linux")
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
        let base = PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::MULTI_WINDOW;
        if cfg!(any(feature = "gtk", feature = "gtk-ffi")) {
            base | PlatformCapabilities::CURSOR
        } else {
            base
        }
    }

    fn set_cursor(
        &mut self,
        id: WindowId,
        cursor: forma_kernel::CursorIcon,
    ) -> Result<(), FormaError> {
        #[cfg(any(feature = "gtk", feature = "gtk-ffi"))]
        {
            let window = self.core.open_handle(id, "Linux")?;
            let _ = window;
            if let Some(entry) = self.core.get(id) {
                entry.handle.set_cursor(cursor);
            }
            Ok(())
        }
        #[cfg(not(any(feature = "gtk", feature = "gtk-ffi")))]
        {
            let _ = (id, cursor);
            Err(forma_runtime::capability_denied(
                "cursor",
                "GTK4 cursor requires gtk or gtk-ffi feature",
            ))
        }
    }
}

impl PresentTarget for LinuxSurface {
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
                    extension: "platform.linux".to_owned(),
                    reason: "LinuxSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        let target = self.core.get(window).filter(|w| w.open).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Linux 窗口 {window:?} 未打开或已关闭"),
            }
        })?;
        let (stride, expected) =
            checked_packed_rgba_frame("Linux", pixels.width, pixels.height, pixels.rgba.len())?;
        target
            .handle
            .present_rgba(&pixels.rgba, pixels.width, pixels.height, stride, expected)?;
        Ok(PresentOutcome::PresentedFull)
    }
}

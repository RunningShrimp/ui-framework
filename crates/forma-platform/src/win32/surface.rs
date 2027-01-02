//! Win32 表面:实现 [`Surface`] 与 [`PresentTarget`],把 WM_* 消息翻译为
//! [`NativeEvent`]/[`ShellEvent`],并用 `StretchDIBits` 把 CPU 帧贴到窗口。
//!
//! 坐标约定:Win32 客户区原点在左上、y 轴向下,与 UI 一致,无需翻转。

use std::collections::{BTreeMap, VecDeque};
use std::marker::PhantomData;
use std::time::Duration;

use forma_kernel::{
    ClipboardPayload, CommandTree, CursorIcon, DragDropEvent, FileDialogRequest, FormaError,
    KeyModifiers, Modifiers, NativeBackdrop, PointerButton, ScrollDelta, ScrollPhase,
};
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    AxAction, ImeCursorRect, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::common::blit::convert_rgba_to_bgra_opaque;
use crate::common::surface_core::SurfaceCore;
use crate::win32::decode::{
    AxUpdateDelta, EnvironmentEvent, MAX_ENV_EVENT_QUEUE, Win32AxElement, Win32HostAxState,
    Win32VsyncDriver, physical_to_logical, push_bounded_fifo, scale_from_dpi,
    take_ime_end_should_cancel,
};
use crate::win32::ffi;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

#[derive(Clone, Copy, Debug, Default)]
struct WindowImeState {
    committed: bool,
    cancelled_empty: bool,
}

/// Win32 表面:窗口表 + 事件队列 + 待上屏帧缓冲(`!Send + !Sync`,绑定创建线程消息队列与 `HWND`)。
///
/// 字段声明顺序具有安全性含义:Rust 按自上而下顺序 `Drop`,故 `gpu_backends` 必须排在
/// 最前,确保先释放 `wgpu::Surface` 再调用 `DestroyWindow(hwnd)`。
pub struct Win32Surface {
    #[cfg(feature = "gpu")]
    gpu_backends: BTreeMap<u64, forma_render::GpuWindowBackend>,
    #[cfg(feature = "gpu")]
    gpu_fallback_cpu: bool,
    #[cfg(feature = "gpu")]
    consecutive_gpu_failures: u8,
    core: SurfaceCore<isize>,
    open_windows: BTreeMap<u64, isize>,
    vsync: Win32VsyncDriver,
    last_vsync_ns: Option<u64>,
    bgra: Vec<u8>,
    ime: crate::ImeBridgeState,
    ime_states: BTreeMap<u64, WindowImeState>,
    last_modifiers: KeyModifiers,
    last_pointer_button: Option<PointerButton>,
    pending_pointer_buttons: Vec<(WindowId, PointerButton, f32, f32, bool)>,
    pending_key_modifiers: Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)>,
    pending_ime_events: Vec<ImeEvent>,
    ax_state: Win32HostAxState,
    pending_menu_commands: Vec<String>,
    env_events: VecDeque<EnvironmentEvent>,
    registered_fonts: BTreeMap<u64, std::sync::Arc<[u8]>>,
    clipboard_authorized: bool,
    file_dialog_authorized: bool,
    drag_trackers: BTreeMap<u64, crate::common::drag_drop::DragDropTracker>,
    tray_items: BTreeMap<u64, (isize, u32)>,
    tray_menu_item_ids: BTreeMap<(u64, u32), u64>,
    tray_cmd_ids_by_handle: BTreeMap<u64, Vec<u16>>,
    hotkey_items: BTreeMap<u64, (isize, i32)>,
    pending_hotkey_triggers: VecDeque<u64>,
    pending_tray_events: VecDeque<crate::win32::decode::Win32TrayEvent>,
    pending_shell_events: VecDeque<crate::shell::ShellEvent>,
    next_shell_id: u64,
    tray_cmd_alloc: crate::win32::decode::Win32TrayCmdIdAllocator,
    pending_tray_removals: std::sync::Arc<std::sync::Mutex<Vec<u64>>>,
    pending_hotkey_removals: std::sync::Arc<std::sync::Mutex<Vec<u64>>>,
    _not_send_sync: PhantomData<*const ()>,
}

impl Default for Win32Surface {
    fn default() -> Self {
        Self {
            #[cfg(feature = "gpu")]
            gpu_backends: BTreeMap::new(),
            #[cfg(feature = "gpu")]
            gpu_fallback_cpu: false,
            #[cfg(feature = "gpu")]
            consecutive_gpu_failures: 0,
            core: SurfaceCore::default(),
            open_windows: BTreeMap::new(),
            vsync: Win32VsyncDriver::monotonic_fallback(
                crate::DEFAULT_VSYNC_REFRESH_HZ,
                crate::VsyncFallbackReason::DisplayHandleUnavailable,
            ),
            last_vsync_ns: None,
            bgra: Vec::new(),
            ime: crate::ImeBridgeState::default(),
            ime_states: BTreeMap::new(),
            last_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            pending_pointer_buttons: Vec::new(),
            pending_key_modifiers: Vec::new(),
            pending_ime_events: Vec::new(),
            ax_state: Win32HostAxState::new(),
            pending_menu_commands: Vec::new(),
            env_events: VecDeque::new(),
            registered_fonts: BTreeMap::new(),
            // Match pre-Wave-25 behavior and Win32ShellBridge::default().
            clipboard_authorized: true,
            file_dialog_authorized: false,
            drag_trackers: BTreeMap::new(),
            tray_items: BTreeMap::new(),
            tray_menu_item_ids: BTreeMap::new(),
            tray_cmd_ids_by_handle: BTreeMap::new(),
            hotkey_items: BTreeMap::new(),
            pending_hotkey_triggers: VecDeque::new(),
            pending_tray_events: VecDeque::new(),
            pending_shell_events: VecDeque::new(),
            next_shell_id: 1,
            tray_cmd_alloc: crate::win32::decode::Win32TrayCmdIdAllocator::new(),
            pending_tray_removals: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            pending_hotkey_removals: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            _not_send_sync: PhantomData,
        }
    }
}

impl std::fmt::Debug for Win32Surface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Win32Surface")
            .field("open_windows", &self.open_windows.len())
            .field("env_events", &self.env_events.len())
            .field("pending_menu_commands", &self.pending_menu_commands.len())
            .field("clipboard_authorized", &self.clipboard_authorized)
            .field("file_dialog_authorized", &self.file_dialog_authorized)
            .finish()
    }
}

impl Drop for Win32Surface {
    fn drop(&mut self) {
        self.drain_shell_removals();
        for (_id, (hwnd, uid)) in core::mem::take(&mut self.tray_items) {
            let _ = ffi::remove_tray_icon(hwnd, uid);
        }
        for (_id, (hwnd, hkid)) in core::mem::take(&mut self.hotkey_items) {
            let _ = ffi::unregister_global_hotkey(hwnd, hkid);
        }
        // Release GPU surfaces before destroying any owning HWNDs.
        #[cfg(feature = "gpu")]
        {
            self.gpu_backends.clear();
        }
        for (id, hwnd) in core::mem::take(&mut self.open_windows) {
            ffi::destroy(id, hwnd);
        }
    }
}

impl Win32Surface {
    fn reclaim_tray_cmd_ids(&mut self, handle_id: u64) {
        self.tray_menu_item_ids
            .retain(|&(tid, _), _| tid != handle_id);
        if let Some(ids) = self.tray_cmd_ids_by_handle.remove(&handle_id) {
            self.tray_cmd_alloc.free_all(ids);
        }
    }

    fn drain_shell_removals(&mut self) {
        let tray_ids: Vec<u64> = self
            .pending_tray_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for id in tray_ids {
            self.reclaim_tray_cmd_ids(id);
            if let Some((hwnd, uid)) = self.tray_items.remove(&id) {
                let _ = ffi::remove_tray_icon(hwnd, uid);
            }
        }
        let hotkey_ids: Vec<u64> = self
            .pending_hotkey_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for id in hotkey_ids {
            if let Some((hwnd, hkid)) = self.hotkey_items.remove(&id) {
                let _ = ffi::unregister_global_hotkey(hwnd, hkid);
            }
        }
    }

    fn cleanup_shell_items_for_hwnd(&mut self, hwnd: isize) {
        let tray_ids: Vec<u64> = self
            .tray_items
            .iter()
            .filter(|(_, (owner, _))| *owner == hwnd)
            .map(|(&id, _)| id)
            .collect();
        for id in tray_ids {
            if let Some((owner, uid)) = self.tray_items.remove(&id) {
                self.reclaim_tray_cmd_ids(id);
                let _ = ffi::remove_tray_icon(owner, uid);
            }
        }
        let hotkey_ids: Vec<u64> = self
            .hotkey_items
            .iter()
            .filter(|(_, (owner, _))| *owner == hwnd)
            .map(|(&id, _)| id)
            .collect();
        for id in hotkey_ids {
            if let Some((owner, hkid)) = self.hotkey_items.remove(&id) {
                let _ = ffi::unregister_global_hotkey(owner, hkid);
            }
        }
    }

    /// Take queued global hotkey trigger IDs drained since the last poll (bounded FIFO).
    pub fn take_hotkey_triggers(&mut self) -> Vec<u64> {
        self.pending_hotkey_triggers.drain(..).collect()
    }
    /// 初始化 Win32 后端(首次调用注册窗口类)。
    pub fn new() -> Result<Self, FormaError> {
        crate::install_system_locale_provider();
        ffi::init().map_err(|reason| FormaError::InvalidOperation { reason })?;
        let mut surface = Self::default();
        surface.vsync = Win32VsyncDriver::new();
        Ok(surface)
    }

    /// 返回 Win32 VSync 驱动只读引用（`SPEC-V4-01-R4`）。
    #[must_use]
    pub const fn vsync_driver(&self) -> &Win32VsyncDriver {
        &self.vsync
    }

    /// 返回 Win32 VSync 驱动可变引用（`SPEC-V4-01-R4`）。
    pub fn vsync_driver_mut(&mut self) -> &mut Win32VsyncDriver {
        &mut self.vsync
    }

    /// Most recent monotonic VSync timestamp observed during `poll()`.
    #[must_use]
    pub const fn last_vsync_ns(&self) -> Option<u64> {
        self.last_vsync_ns
    }

    /// 查询当前 Windows 系统应用主题是否为深色模式(`AppsUseLightTheme == 0`,失败回退 `false`)。
    #[must_use]
    pub fn is_dark_mode(&self) -> bool {
        ffi::is_dark_mode()
    }

    /// 查询当前 Windows 系统是否开启高对比度模式(`SPI_GETHIGHCONTRAST`,失败回退 `false`)。
    #[must_use]
    pub fn prefers_high_contrast(&self) -> bool {
        ffi::prefers_high_contrast()
    }

    /// 查询当前 Windows 系统是否偏好减少动效(`!SPI_GETCLIENTAREAANIMATION`,失败回退 `false`)。
    #[must_use]
    pub fn prefers_reduced_motion(&self) -> bool {
        ffi::prefers_reduced_motion()
    }

    /// 排空 `WM_SETTINGCHANGE` 产生的有界环境偏好变化事件(FIFO,容量 256)。
    #[must_use]
    pub fn take_environment_events(&mut self) -> Vec<EnvironmentEvent> {
        self.env_events.drain(..).collect()
    }

    /// 应用原生 Win32 菜单栏到指定窗口。
    ///
    /// # Errors
    /// 窗口未知/已关闭/无存活 `HWND` 或 Win32 菜单构建/挂接失败时返回 [`FormaError`]。
    pub fn apply_menu(&mut self, window: WindowId, tree: &CommandTree) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::set_menu(hwnd, tree)
    }

    /// 排空已触发的原生菜单命令 ID(`WM_COMMAND`)。
    #[must_use]
    pub fn take_menu_commands(&mut self) -> Vec<String> {
        core::mem::take(&mut self.pending_menu_commands)
    }

    /// 返回当前首个打开窗口 ID(供桥接默认路由使用)。
    #[must_use]
    pub fn first_open_window(&self) -> Option<WindowId> {
        self.open_windows.keys().next().copied().map(WindowId)
    }

    /// 设置是否允许打开原生文件对话框(默认 `false`)。
    pub fn set_file_dialog_authorized(&mut self, allowed: bool) {
        self.file_dialog_authorized = allowed;
    }

    /// 设置是否允许读写系统剪贴板。
    pub fn set_clipboard_authorized(&mut self, allowed: bool) {
        self.clipboard_authorized = allowed;
    }

    /// 设置 Windows 11 DWM 系统背景材质(`None` / `Mica` / `Acrylic`)。
    ///
    /// # Errors
    /// 窗口未知/已关闭或底层 `DwmSetWindowAttribute` 失败时返回 [`FormaError`]。
    pub fn set_backdrop(
        &self,
        window: WindowId,
        backdrop: NativeBackdrop,
    ) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::set_backdrop(hwnd, backdrop)
    }

    /// 设置 Windows 11 沉浸式深色标题栏。
    ///
    /// # Errors
    /// 窗口未知/已关闭或底层 `DwmSetWindowAttribute` 失败时返回 [`FormaError`]。
    pub fn set_dark_titlebar(&self, window: WindowId, dark: bool) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::set_dark_titlebar(hwnd, dark)
    }

    /// 更新 Win32 IME 候选窗光标矩形(优先路由到当前聚焦窗口,避免多窗口相互覆盖)。
    pub fn update_ime_caret_rect(&mut self, rect: ImeCursorRect) {
        self.ime.set_cursor_rect(rect);
        if let Some((_, &hwnd)) = self
            .open_windows
            .iter()
            .find(|(win_id, _)| self.core.get(WindowId(**win_id)).is_some_and(|w| w.focused))
        {
            ffi::set_window_ime_cursor_rect(hwnd, rect);
        } else {
            ffi::set_ime_cursor_rect(rect);
        }
    }

    /// 更新指定 Win32 窗口的 IME 候选窗光标矩形，避免多窗口相互覆盖。
    ///
    /// # Errors
    /// 窗口未知或已关闭时返回 [`FormaError::InvalidOperation`]。
    pub fn update_window_ime_caret_rect(
        &mut self,
        window: WindowId,
        rect: ImeCursorRect,
    ) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::set_window_ime_cursor_rect(hwnd, rect);
        Ok(())
    }

    /// 排空 IME 事件队列。
    #[must_use]
    pub fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        core::mem::take(&mut self.pending_ime_events)
    }

    /// 应用一条 AccessKit v3 语义树增量更新并同步所有已打开窗口的 Win32 UIA 快照与事件。
    ///
    /// # Errors
    /// 载荷非法时返回 [`FormaError::InvalidOperation`],且不修改既有语义状态。
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        let delta = self.ax_state.apply_accesskit(bytes)?;
        // Sync snapshots on every open window, but raise focus-changed only once on the
        // focused window (falling back to the first open window) to avoid duplicate events.
        let focus_target = self
            .open_windows
            .iter()
            .find(|(id, _)| self.core.get(WindowId(**id)).is_some_and(|w| w.focused))
            .map(|(id, _)| *id)
            .or_else(|| self.first_open_window().map(|id| id.0));
        for (&win_id, &hwnd) in &self.open_windows {
            let win_focused = self.core.get(WindowId(win_id)).is_some_and(|w| w.focused);
            let win_delta = AxUpdateDelta {
                layout_changed: delta.layout_changed,
                focus_changed: delta.focus_changed && focus_target == Some(win_id),
            };
            ffi::sync_uia_snapshot(hwnd, &self.ax_state, win_delta, win_focused);
        }
        Ok(())
    }

    /// 返回当前 UIA 无障碍元素快照列表(owned)。
    #[must_use]
    pub fn accessibility_elements(&self) -> Vec<Win32AxElement> {
        self.ax_state.elements()
    }

    /// 返回当前 UIA 无障碍焦点节点 ID。
    #[must_use]
    pub const fn accessibility_focus(&self) -> Option<u64> {
        self.ax_state.focus()
    }

    /// 入队一条 UIA 反向语义动作(有界 256 FIFO)。
    pub fn push_semantic_action(&mut self, raw_node_id: u64, action: AxAction) {
        self.ax_state.push_semantic_action(raw_node_id, action);
    }

    /// 排空 UIA 反向语义动作队列。
    #[must_use]
    pub fn take_semantic_actions(
        &mut self,
        live_nodes: &[u64],
    ) -> Vec<(forma_kernel::NodeId, AxAction)> {
        self.ax_state.take_semantic_actions(live_nodes)
    }

    /// 最近一次键盘事件携带的修饰键掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.last_modifiers
    }

    /// 最近一次指针事件按键。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    /// 排空逐事件保留的指针按键队列 `(window, button, x, y, pressed)`。
    pub fn take_pointer_button_events(&mut self) -> Vec<(WindowId, PointerButton, f32, f32, bool)> {
        core::mem::take(&mut self.pending_pointer_buttons)
    }

    /// 排空逐事件保留的键盘修饰键队列 `(window, key, modifiers, pressed)`。
    pub fn take_key_modifier_events(
        &mut self,
    ) -> Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)> {
        core::mem::take(&mut self.pending_key_modifiers)
    }

    /// 读取系统剪贴板文本。
    #[must_use]
    pub fn read_clipboard(&self, id: WindowId) -> Option<String> {
        if !self.clipboard_authorized {
            return None;
        }
        let hwnd = self.core.open_handle(id, "Win32").ok()?;
        ffi::read_clipboard_text(hwnd)
    }

    /// 写入系统剪贴板文本（强制 4 MiB 与授权校验）。
    pub fn write_clipboard(&self, id: WindowId, text: &str) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::write_clipboard_text(hwnd, text, self.clipboard_authorized)
    }

    /// 读取系统富剪贴板载荷（`CF_UNICODETEXT` / `HTML Format` / `CF_DIBV5|CF_DIB` / `CF_HDROP`）。
    #[must_use]
    pub fn read_clipboard_payload(&self, id: WindowId) -> Option<ClipboardPayload> {
        if !self.clipboard_authorized {
            return None;
        }
        let hwnd = self.core.open_handle(id, "Win32").ok()?;
        ffi::read_clipboard_payload(hwnd)
    }

    /// 原子写入系统富剪贴板载荷。
    pub fn write_clipboard_payload(
        &self,
        id: WindowId,
        payload: &ClipboardPayload,
    ) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::write_clipboard_payload(hwnd, payload, self.clipboard_authorized)
    }

    /// 排空指定窗口的 OLE `IDropTarget` 跨应用拖放事件。
    pub fn drain_drag_drop_events(&mut self, id: WindowId) -> Vec<DragDropEvent> {
        self.pump_os();
        self.drag_trackers
            .get_mut(&id.0)
            .map(crate::common::drag_drop::DragDropTracker::drain)
            .unwrap_or_default()
    }

    /// 仅供 `tests/win32_clipboard.rs` 验证 `IDropTarget` 虚表序列。
    #[doc(hidden)]
    pub fn probe_drop_target_sequence(
        &self,
        id: WindowId,
        uris: &[String],
        x: i32,
        y: i32,
    ) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::probe_drop_target_sequence(hwnd, id.0, uris, x, y)
    }

    /// 打开 Win32 原生文件对话框（默认拒绝未授权上下文）。
    pub fn open_file_dialog(
        &self,
        id: WindowId,
        req: &FileDialogRequest,
    ) -> Result<Vec<String>, FormaError> {
        crate::guard_file_dialog(self.file_dialog_authorized, req)?;
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::open_file_dialog(hwnd, req)
    }

    fn drain_ffi_shell_events(&mut self) {
        for hkid in ffi::drain_hotkey_events() {
            if let Some((&logical_id, _)) =
                self.hotkey_items.iter().find(|(_, (_, id))| *id == hkid)
            {
                push_bounded_fifo(
                    &mut self.pending_hotkey_triggers,
                    logical_id,
                    MAX_ENV_EVENT_QUEUE,
                );
                push_bounded_fifo(
                    &mut self.pending_shell_events,
                    crate::shell::ShellEvent::GlobalHotkeyTriggered {
                        hotkey_id: logical_id,
                    },
                    MAX_ENV_EVENT_QUEUE,
                );
            }
        }
        for ev in ffi::drain_tray_events() {
            let (translated_ev, mapped) = match ev {
                crate::win32::decode::Win32TrayEvent::Activated { uid } => (
                    ev,
                    self.tray_items
                        .iter()
                        .find(|(_, (_, u))| *u == uid)
                        .map(|(&tray_id, _)| crate::shell::ShellEvent::TrayActivated { tray_id }),
                ),
                crate::win32::decode::Win32TrayEvent::MenuCommand { uid, command_id } => {
                    if let Some((&tray_id, _)) =
                        self.tray_items.iter().find(|(_, (_, u))| *u == uid)
                    {
                        let item_id = self
                            .tray_menu_item_ids
                            .get(&(tray_id, command_id))
                            .copied()
                            .unwrap_or_else(|| u64::from(command_id));
                        let caller_cmd_id = u32::try_from(item_id).unwrap_or(command_id);
                        (
                            crate::win32::decode::Win32TrayEvent::MenuCommand {
                                uid,
                                command_id: caller_cmd_id,
                            },
                            Some(crate::shell::ShellEvent::MenuItemTriggered { tray_id, item_id }),
                        )
                    } else {
                        (ev, None)
                    }
                }
            };
            push_bounded_fifo(
                &mut self.pending_tray_events,
                translated_ev,
                MAX_ENV_EVENT_QUEUE,
            );
            if let Some(shell_ev) = mapped {
                push_bounded_fifo(
                    &mut self.pending_shell_events,
                    shell_ev,
                    MAX_ENV_EVENT_QUEUE,
                );
            }
        }
    }

    /// 排空平台层消息,完成翻译并缓存。
    pub fn pump_os(&mut self) {
        for raw in ffi::pump() {
            self.translate(raw);
        }
        for ev in ffi::drain_env_events() {
            push_bounded_fifo(&mut self.env_events, ev, MAX_ENV_EVENT_QUEUE);
        }
        self.drain_ffi_shell_events();
    }

    /// 取走自上次调用以来的平台事件(供宿主转换成 `EngineInput`)。
    pub fn take_native(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    /// 窗口句柄(测试/诊断用)。
    #[must_use]
    pub fn handle(&self, id: WindowId) -> Option<isize> {
        self.core.get(id).map(|w| w.handle)
    }

    fn translate(&mut self, raw: ffi::RawEvent) {
        let id = WindowId(raw.id);
        let Some(window) = self.core.get_mut(id) else {
            return;
        };
        let mut shell_event = None;
        let mut native_event = None;
        let ptr_scale = if window.scale_factor.is_finite() && window.scale_factor > 0.0 {
            window.scale_factor
        } else {
            1.0
        };
        match raw.kind {
            ffi::RawKind::Resize { width, height, dpi } => {
                // Guard against minimized 0x0 client rects so logical dimensions are preserved.
                if width == 0 || height == 0 {
                    return;
                }
                let scale = scale_from_dpi(dpi);
                let logical_w = physical_to_logical(width.min(i32::MAX as u32) as i32, dpi)
                    .round()
                    .max(1.0) as u32;
                let logical_h = physical_to_logical(height.min(i32::MAX as u32) as i32, dpi)
                    .round()
                    .max(1.0) as u32;
                window.width = logical_w;
                window.height = logical_h;
                window.scale_factor = scale;
                #[cfg(feature = "gpu")]
                if let Some(backend) = self.gpu_backends.get_mut(&id.0) {
                    let bw = width.min(u32::from(u16::MAX)) as u16;
                    let bh = height.min(u32::from(u16::MAX)) as u16;
                    backend.resize(bw, bh);
                }
                shell_event = Some(ShellEvent::Resized {
                    id,
                    width: logical_w,
                    height: logical_h,
                    scale_factor: scale,
                });
            }
            ffi::RawKind::Dpi { dpi } => {
                window.scale_factor = scale_from_dpi(dpi);
                shell_event = Some(ShellEvent::ScaleChanged {
                    id,
                    scale_factor: window.scale_factor,
                });
            }
            ffi::RawKind::Focus { focused } => {
                let focus_changed_win = window.focused != focused;
                window.focused = focused;
                let hwnd = window.handle;
                ffi::sync_uia_snapshot(
                    hwnd,
                    &self.ax_state,
                    AxUpdateDelta {
                        layout_changed: false,
                        focus_changed: focus_changed_win
                            && focused
                            && self.ax_state.focus().is_some(),
                    },
                    focused,
                );
                shell_event = Some(ShellEvent::FocusChanged { id, focused });
            }
            ffi::RawKind::Redraw => shell_event = Some(ShellEvent::RedrawRequested { id }),
            ffi::RawKind::Close => shell_event = Some(ShellEvent::CloseRequested { id }),
            ffi::RawKind::Move { x, y } => {
                native_event = Some(NativeEvent::PointerMoved {
                    id,
                    x: x / ptr_scale,
                    y: y / ptr_scale,
                });
            }
            ffi::RawKind::Down { x, y, button } => {
                let (lx, ly) = (x / ptr_scale, y / ptr_scale);
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons
                    .push((id, button, lx, ly, true));
                native_event = Some(NativeEvent::PointerPressed { id, x: lx, y: ly });
            }
            ffi::RawKind::Up { x, y, button } => {
                let (lx, ly) = (x / ptr_scale, y / ptr_scale);
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons
                    .push((id, button, lx, ly, false));
                native_event = Some(NativeEvent::PointerReleased { id, x: lx, y: ly });
            }
            ffi::RawKind::Wheel { x, y, delta_y } => {
                // Negate Win32 WM_MOUSEWHEEL polarity (+120 = scroll up) to canonical +dy = scroll down.
                native_event = Some(NativeEvent::Scroll {
                    id,
                    x: x / ptr_scale,
                    y: y / ptr_scale,
                    delta: ScrollDelta {
                        dx: 0.0,
                        dy: -delta_y,
                        phase: ScrollPhase::Update,
                    },
                    modifiers: Modifiers::from_key_modifiers(self.last_modifiers),
                });
            }
            ffi::RawKind::Wheel2D {
                x,
                y,
                delta_x,
                delta_y,
            } => {
                native_event = Some(NativeEvent::Scroll {
                    id,
                    x: x / ptr_scale,
                    y: y / ptr_scale,
                    delta: ScrollDelta {
                        dx: delta_x,
                        dy: delta_y,
                        phase: ScrollPhase::Update,
                    },
                    modifiers: Modifiers::from_key_modifiers(self.last_modifiers),
                });
            }
            ffi::RawKind::KeyDown { key, modifiers } => {
                self.last_modifiers = modifiers;
                let mapped = map_key(key);
                self.pending_key_modifiers
                    .push((id, mapped, modifiers, true));
                if let Some(key) = mapped {
                    native_event = Some(NativeEvent::KeyPressed {
                        id,
                        key,
                        shift: modifiers.contains(KeyModifiers::SHIFT),
                    });
                }
            }
            ffi::RawKind::KeyUp { key, modifiers } => {
                self.last_modifiers = modifiers;
                let mapped = map_key(key);
                self.pending_key_modifiers
                    .push((id, mapped, modifiers, false));
                if let Some(key) = mapped {
                    native_event = Some(NativeEvent::KeyReleased {
                        id,
                        key,
                        shift: modifiers.contains(KeyModifiers::SHIFT),
                    });
                }
            }
            ffi::RawKind::Char { ch } => {
                if !ch.is_control() {
                    shell_event = Some(ShellEvent::TextInput {
                        id,
                        text: ch.to_string(),
                    });
                }
            }
            ffi::RawKind::ImeStart => {
                let st = self.ime_states.entry(id.0).or_default();
                st.committed = false;
                st.cancelled_empty = false;
                self.pending_ime_events.push(ImeEvent::Begin);
                shell_event = Some(ShellEvent::CompositionBegan { id });
            }
            ffi::RawKind::ImePreedit { text } => {
                let st = self.ime_states.entry(id.0).or_default();
                if text.is_empty() {
                    st.cancelled_empty = true;
                } else {
                    st.committed = false;
                    st.cancelled_empty = false;
                }
                let ev = self
                    .ime
                    .set_preedit(&text, text.encode_utf16().count() as u32);
                self.pending_ime_events.push(ev);
                shell_event = if text.is_empty() {
                    Some(ShellEvent::CompositionCancelled { id })
                } else {
                    Some(ShellEvent::CompositionUpdated { id, text })
                };
            }
            ffi::RawKind::ImeCommit { text } => {
                let st = self.ime_states.entry(id.0).or_default();
                st.cancelled_empty = false;
                if !text.is_empty() {
                    st.committed = true;
                }
                let ev = self.ime.commit(&text);
                self.pending_ime_events.push(ev);
                shell_event = Some(ShellEvent::CompositionEnded { id, text });
            }
            ffi::RawKind::ImeEnd => {
                let st = self.ime_states.entry(id.0).or_default();
                if st.cancelled_empty {
                    st.committed = false;
                    st.cancelled_empty = false;
                } else if take_ime_end_should_cancel(&mut st.committed) {
                    let ev = self.ime.cancel();
                    self.pending_ime_events.push(ev);
                    shell_event = Some(ShellEvent::CompositionCancelled { id });
                }
            }
            ffi::RawKind::MenuCommand { command_id } => {
                self.pending_menu_commands.push(command_id);
            }
            ffi::RawKind::SemanticAction { node_id, action } => {
                self.ax_state.push_semantic_action(node_id, action);
            }
            ffi::RawKind::DragDrop { event } => {
                let _ = self.drag_trackers.entry(id.0).or_default().push(event);
            }
        }
        if let Some(ev) = shell_event {
            self.core.push_event(ev);
        }
        if let Some(ev) = native_event {
            self.core.push_native(ev);
        }
    }
}

/// 虚拟键码 → 内核键位(仅焦点/编辑所需键)。
fn map_key(vk: u32) -> Option<NativeKey> {
    match vk {
        0x08 => Some(NativeKey::Backspace),
        0x09 => Some(NativeKey::Tab),
        0x0D => Some(NativeKey::Enter),
        0x1B => Some(NativeKey::Escape),
        0x20 => Some(NativeKey::Space),
        0x23 => Some(NativeKey::End),
        0x24 => Some(NativeKey::Home),
        0x25 => Some(NativeKey::ArrowLeft),
        0x26 => Some(NativeKey::ArrowUp),
        0x27 => Some(NativeKey::ArrowRight),
        0x28 => Some(NativeKey::ArrowDown),
        0x2E => Some(NativeKey::Delete),
        _ => None,
    }
}

impl Surface for Win32Surface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let id = self.core.insert_window_with(0, spec, false, |id| {
            ffi::create_window(&spec.title, spec.width, spec.height, id.0)
                .map_err(|reason| FormaError::InvalidOperation { reason })
        })?;
        if let Some(window) = self.core.get(id) {
            self.open_windows.insert(id.0, window.handle);
            let win_focused = window.focused;
            ffi::show(window.handle);
            if !self.ax_state.elements().is_empty() || self.ax_state.focus().is_some() {
                ffi::sync_uia_snapshot(
                    window.handle,
                    &self.ax_state,
                    AxUpdateDelta::default(),
                    win_focused,
                );
            }
        }
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        use crate::VsyncDriver;

        self.drain_shell_removals();
        // Strictly non-blocking: `Win32VsyncDriver::request_next_tick` calls blocking `DwmFlush`,
        // so it must NEVER run inside `poll()` (only after CPU `present_bgra`).
        if let Some(ts) = self.vsync_driver_mut().poll_tick_ns() {
            self.last_vsync_ns = Some(ts);
        }
        self.pump_os();
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.core.close_window_checked(id, "Win32")? {
            let hwnd = window.handle;
            // Drop GPU surface before DestroyWindow tears down the HWND.
            #[cfg(feature = "gpu")]
            {
                self.gpu_backends.remove(&id.0);
            }
            self.open_windows.remove(&id.0);
            self.ime_states.remove(&id.0);
            self.drag_trackers.remove(&id.0);
            if self.open_windows.is_empty() {
                self.ax_state.clear();
            }
            self.cleanup_shell_items_for_hwnd(hwnd);
            ffi::destroy(id.0, hwnd);
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        let _ = self.core.set_title_checked(id, title, "Win32")?;
        ffi::set_title(hwnd, title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::invalidate(hwnd);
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
        crate::win32::decode::win32_shell_capabilities(
            !self.tray_items.is_empty(),
            ffi::win32_toast_available(),
            cfg!(feature = "gpu"),
        )
    }

    fn set_cursor(&mut self, id: WindowId, cursor: CursorIcon) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::set_window_cursor(hwnd, cursor);
        Ok(())
    }
}

impl crate::shell::OsShell for Win32Surface {
    fn apply_window_chrome(
        &mut self,
        window: WindowId,
        spec: &forma_kernel::WindowChromeSpec,
    ) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        let _ = self.core.set_title_checked(window, &spec.title, "Win32")?;
        ffi::set_title(hwnd, &spec.title);
        ffi::apply_window_chrome_cache(hwnd, spec);
        self.set_backdrop(window, spec.backdrop)?;
        Ok(())
    }

    fn set_chrome_interactive_rects(
        &mut self,
        window: WindowId,
        rects: &[forma_kernel::Rect],
    ) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::set_chrome_interactive_rects(hwnd, rects);
        Ok(())
    }

    fn open_popup(
        &mut self,
        parent: WindowId,
        spec: &crate::shell::NativePopupSpec,
    ) -> Result<crate::shell::NativePopupHandle, FormaError> {
        let parent_hwnd = self.core.open_handle(parent, "Win32")?;
        let win_spec = WindowSpec::new("", spec.width.max(1), spec.height.max(1));
        let mut created_hwnd = 0isize;
        let id = self
            .core
            .insert_window_with(0isize, &win_spec, false, |win_id| {
                let hwnd = ffi::create_popup_window(
                    parent_hwnd,
                    win_id.0,
                    spec.anchor.x,
                    spec.anchor.y + spec.anchor.height,
                    spec.width,
                    spec.height,
                )?;
                created_hwnd = hwnd;
                Ok(hwnd)
            })?;
        self.open_windows.insert(id.0, created_hwnd);
        Ok(crate::shell::NativePopupHandle { window: id, parent })
    }

    fn create_tray(
        &mut self,
        spec: &crate::shell::TraySpec,
    ) -> Result<crate::shell::TrayHandle, FormaError> {
        let Some(first_id) = self.first_open_window() else {
            return Err(FormaError::InvalidOperation {
                reason: "Win32 tray requires an open owner window".to_owned(),
            });
        };
        let hwnd = self.core.open_handle(first_id, "Win32")?;
        let id = self.next_shell_id;
        self.next_shell_id = self.next_shell_id.saturating_add(1);
        // `NOTIFYICON_VERSION_4` delivers `uID` in `HIWORD(lparam)` (16-bit max 65,535 active IDs).
        let uid = (id & 0xFFFF) as u32;
        ffi::create_tray_icon(hwnd, uid, &spec.tooltip, spec.icon.as_deref())?;
        self.tray_items.insert(id, (hwnd, uid));
        if !spec.menu.is_empty() {
            let (menu_items, accels) = crate::win32::decode::build_win32_tray_menu_items_with_alloc(
                &spec.menu,
                &mut self.tray_cmd_alloc,
            );
            let mut allocated_ids = Vec::with_capacity(menu_items.len());
            for item in &menu_items {
                if !item.separator {
                    if let Ok(cmd) = u16::try_from(item.command_id) {
                        allocated_ids.push(cmd);
                    }
                    self.tray_menu_item_ids
                        .insert((id, item.command_id), item.id);
                }
            }
            if !allocated_ids.is_empty() {
                self.tray_cmd_ids_by_handle.insert(id, allocated_ids);
            }
            ffi::set_tray_menu_items(hwnd, uid, menu_items, accels);
        }
        Ok(crate::shell::TrayHandle::new(
            id,
            Some(std::sync::Arc::clone(&self.pending_tray_removals)),
        ))
    }

    fn remove_tray(&mut self, mut handle: crate::shell::TrayHandle) -> Result<(), FormaError> {
        let id = handle.id();
        self.reclaim_tray_cmd_ids(id);
        if let Some((hwnd, uid)) = self.tray_items.remove(&id) {
            ffi::remove_tray_icon(hwnd, uid)?;
        }
        handle.mark_removed();
        Ok(())
    }

    fn register_global_hotkey(
        &mut self,
        spec: &crate::shell::GlobalHotkeySpec,
    ) -> Result<crate::shell::GlobalHotkeyHandle, FormaError> {
        spec.validate()?;
        // Reject `hwnd == 0` via `ffi::register_global_hotkey` because thread-queue `WM_HOTKEY`
        // messages are never routed to `wnd_proc` without a live owner window.
        let hwnd = self
            .first_open_window()
            .and_then(|w| self.handle(w))
            .unwrap_or(0);
        let id = self.next_shell_id;
        self.next_shell_id = self.next_shell_id.saturating_add(1);
        let hkid = (id & 0x7FFF_FFFF) as i32;
        ffi::register_global_hotkey(hwnd, hkid, &spec.shortcut)?;
        self.hotkey_items.insert(id, (hwnd, hkid));
        Ok(crate::shell::GlobalHotkeyHandle::new(
            id,
            spec.shortcut.clone(),
            Some(std::sync::Arc::clone(&self.pending_hotkey_removals)),
        ))
    }

    fn unregister_global_hotkey(
        &mut self,
        mut handle: crate::shell::GlobalHotkeyHandle,
    ) -> Result<(), FormaError> {
        let id = handle.id();
        if let Some((hwnd, hkid)) = self.hotkey_items.remove(&id) {
            ffi::unregister_global_hotkey(hwnd, hkid)?;
        }
        handle.mark_removed();
        Ok(())
    }

    fn save_file_dialog(
        &mut self,
        authorized: bool,
        spec: &crate::shell::SaveFileDialogSpec,
    ) -> Result<Option<String>, FormaError> {
        if !authorized {
            return Err(forma_runtime::capability_denied(
                "file_dialog",
                "save file dialog denied for unauthorized context",
            ));
        }
        spec.validate()?;
        let hwnd = self
            .first_open_window()
            .and_then(|w| self.handle(w))
            .unwrap_or(0);
        ffi::save_file_dialog(hwnd, spec)
    }

    fn send_notification(
        &mut self,
        spec: &crate::shell::NotificationSpec,
    ) -> Result<(), FormaError> {
        spec.validate()?;
        if ffi::send_toast_notification(spec).is_ok() {
            return Ok(());
        }
        let Some(&(hwnd, uid)) = self.tray_items.values().next() else {
            return Err(forma_runtime::capability_denied(
                "notifications",
                "WinRT Toast failed and no active tray item exists for balloon fallback",
            ));
        };
        ffi::send_balloon_notification(
            hwnd,
            uid,
            &spec.title,
            spec.subtitle.as_deref(),
            &spec.body,
            spec.silent,
        )
    }

    fn start_drag(
        &mut self,
        window: WindowId,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        let _hwnd = self.core.open_handle(window, "Win32")?;
        ffi::start_drag(payload)
    }

    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        let reason = match kind {
            crate::shell::PermissionKind::Notifications => {
                "Win32 notification permission status requires packaged AUMID and Windows.UI.Notifications query"
            }
            other => {
                return Err(forma_runtime::capability_denied(
                    "permissions",
                    format!(
                        "Win32 permission query unsupported without WinRT DeviceAccessInformation broker for {other:?}"
                    ),
                ));
            }
        };
        Err(forma_runtime::capability_denied("permissions", reason))
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        self.query_permission(kind)
    }

    /// Forwarded from Windows custom protocol activation / `WM_COPYDATA` URI launch.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        self.drain_ffi_shell_events();
        self.pending_shell_events.drain(..).collect()
    }
}

impl Win32Surface {
    /// Non-blocking live UIA `IRawElementProviderSimple` + `IInvokeProvider::Invoke` probe (`PG-09`).
    #[doc(hidden)]
    pub fn probe_uia_simple_and_invoke(
        &self,
        window: WindowId,
    ) -> Result<crate::win32::decode::Win32UiaProbeResult, FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::probe_uia_simple_and_invoke(hwnd)
    }

    /// Non-blocking outbound COM DnD probe for `tests/win32_clipboard.rs` (`SPEC-V5-06-R4`).
    #[doc(hidden)]
    pub fn probe_outbound_drag_object(
        &self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<bool, FormaError> {
        ffi::probe_outbound_drag_object(payload)
    }
    /// Register popup context menu items (`(command_id, label)`) for an active tray item.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `handle_id` is unknown.
    pub fn set_tray_menu(
        &mut self,
        handle_id: u64,
        items: Vec<(u32, String)>,
    ) -> Result<(), FormaError> {
        let Some(&(hwnd, uid)) = self.tray_items.get(&handle_id) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown Win32 tray handle {handle_id}"),
            });
        };
        // Translate queued old-menu clicks before reclaiming command IDs to prevent aliasing.
        self.drain_ffi_shell_events();
        self.reclaim_tray_cmd_ids(handle_id);
        let mut allocated_items = Vec::with_capacity(items.len());
        let mut allocated_ids = Vec::with_capacity(items.len());
        for (caller_id, label) in items {
            let Some(cmd_id) = self.tray_cmd_alloc.alloc() else {
                break;
            };
            allocated_ids.push(cmd_id);
            self.tray_menu_item_ids
                .insert((handle_id, u32::from(cmd_id)), u64::from(caller_id));
            allocated_items.push((u32::from(cmd_id), label));
        }
        if !allocated_ids.is_empty() {
            self.tray_cmd_ids_by_handle.insert(handle_id, allocated_ids);
        }
        ffi::set_tray_menu(hwnd, uid, allocated_items);
        Ok(())
    }

    /// Take queued tray activation and context-menu command events.
    pub fn take_tray_events(&mut self) -> Vec<crate::win32::decode::Win32TrayEvent> {
        self.drain_ffi_shell_events();
        self.pending_tray_events.drain(..).collect()
    }
}

impl PresentTarget for Win32Surface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
    }

    #[cfg(feature = "gpu")]
    fn supports_scene_direct(&self) -> bool {
        crate::common::scene_direct_supported(!self.open_windows.is_empty(), self.gpu_fallback_cpu)
    }

    fn register_font_bytes(
        &mut self,
        font_id: u64,
        bytes: std::sync::Arc<[u8]>,
    ) -> Result<(), FormaError> {
        if font_id == 0 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("font_id must be non-zero"),
            });
        }
        #[cfg(feature = "gpu")]
        for backend in self.gpu_backends.values_mut() {
            backend.register_font_bytes(font_id, std::sync::Arc::clone(&bytes))?;
        }
        self.registered_fonts.insert(font_id, bytes);
        Ok(())
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        self.drain_shell_removals();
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
                    let (hwnd, width, height) = {
                        let target = self
                            .core
                            .get(window)
                            .filter(|w| w.open && ffi::is_window_live(window.0, w.handle))
                            .ok_or_else(|| FormaError::CapabilityDenied {
                                extension: String::from("render-gpu-window"),
                                reason: String::from("window has no live Win32 HWND"),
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
                            reason: String::from("Win32 GPU recovery exhausted; fallback to CPU"),
                        });
                    }
                    if !self.gpu_backends.contains_key(&window.0) {
                        let mut backend = match ffi::attach_gpu_window(hwnd, width, height) {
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
                            backend.register_font_bytes(font_id, std::sync::Arc::clone(bytes))?;
                        }
                        self.gpu_backends.insert(window.0, backend);
                    }
                    let (result, exhausted) =
                        if let Some(backend) = self.gpu_backends.get_mut(&window.0) {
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
                #[cfg(not(feature = "gpu"))]
                {
                    let _ = (scene, damage, viewport, scale_factor);
                    return Err(FormaError::CapabilityDenied {
                        extension: "platform.win32".to_owned(),
                        reason: "Win32Surface does not support SceneDirect without gpu feature"
                            .to_owned(),
                    });
                }
            }
        };
        let Some(target) = self.core.get(window).filter(|w| w.open) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("Win32 窗口 {window:?} 未打开或已关闭"),
            });
        };
        convert_rgba_to_bgra_opaque(&pixels.rgba, &mut self.bgra);
        ffi::present_bgra(target.handle, &self.bgra, pixels.width, pixels.height)
            .map_err(|reason| FormaError::InvalidOperation { reason })?;
        // Pace ONLY the CPU `present_bgra` path with `DwmFlush`; vsynced `wgpu` `SceneDirect`
        // `Fifo` present already blocks on swapchain VBlank (calling `DwmFlush` there risks 60->30 FPS).
        {
            use crate::VsyncDriver;
            self.vsync_driver_mut().request_next_tick();
        }
        Ok(PresentOutcome::PresentedFull)
    }
}

#[cfg(all(test, windows))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::{PixelBuffer, RecordedSceneFrame};

    use super::*;

    fn test_frame(width: u32, height: u32) -> PresentFrame {
        PresentFrame::CpuPixels {
            pixels: Arc::new(PixelBuffer {
                width,
                height,
                rgba: vec![0x11; (width * height * 4) as usize],
            }),
            damage: Vec::new(),
        }
    }

    #[test]
    fn win32_surface_new_authorizes_clipboard_and_denies_file_dialog() {
        let default_surface = Win32Surface::default();
        assert!(default_surface.clipboard_authorized);
        assert!(!default_surface.file_dialog_authorized);

        let surface = Win32Surface::new().expect("Win32Surface::new");
        assert!(surface.clipboard_authorized);
        assert!(!surface.file_dialog_authorized);
    }

    #[test]
    fn win32_surface_capabilities_advertise_supported_flags_only() {
        let surface = Win32Surface::default();
        let caps = surface.capabilities();
        assert!(caps.contains(PlatformCapabilities::PRESENT_PIXELS));
        assert!(caps.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(caps.contains(PlatformCapabilities::IME));
        assert!(caps.contains(PlatformCapabilities::CLIPBOARD));
        assert!(caps.contains(PlatformCapabilities::NATIVE_MENU));
        assert!(caps.contains(PlatformCapabilities::ACCESSIBILITY));
        assert!(!caps.contains(PlatformCapabilities::SAFE_AREA));
        assert_eq!(
            caps.contains(PlatformCapabilities::GPU_SURFACE),
            cfg!(feature = "gpu")
        );
    }

    #[test]
    fn win32_surface_unknown_window_close_and_query_guards() {
        let mut surface = Win32Surface::default();
        let unknown = WindowId(999);
        assert_eq!(Surface::size(&surface, unknown), None);
        assert_eq!(surface.scale_factor(unknown), None);
        assert_eq!(surface.handle(unknown), None);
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
        assert!(matches!(
            surface.write_clipboard(unknown, "hello"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_backdrop(unknown, NativeBackdrop::Mica),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_dark_titlebar(unknown, true),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.update_window_ime_caret_rect(unknown, ImeCursorRect::default()),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(surface.read_clipboard(unknown), None);
    }

    #[test]
    fn win32_surface_is_not_send_or_sync() {
        trait AssertNotSend {
            const IS_SEND: bool = false;
        }
        impl<T> AssertNotSend for T {}
        struct SendProbe<T>(PhantomData<T>);
        impl<T: Send> SendProbe<T> {
            const IS_SEND: bool = true;
        }

        trait AssertNotSync {
            const IS_SYNC: bool = false;
        }
        impl<T> AssertNotSync for T {}
        struct SyncProbe<T>(PhantomData<T>);
        impl<T: Sync> SyncProbe<T> {
            const IS_SYNC: bool = true;
        }

        const _: () = {
            assert!(SendProbe::<i32>::IS_SEND);
            assert!(SyncProbe::<i32>::IS_SYNC);
            assert!(!SendProbe::<Win32Surface>::IS_SEND);
            assert!(!SyncProbe::<Win32Surface>::IS_SYNC);
        };
    }

    #[test]
    fn win32_surface_present_frame_rejects_scene_direct_and_unknown_or_zero_size() {
        let mut surface = Win32Surface::default();
        assert!(matches!(
            surface.present_frame(
                WindowId(42),
                PresentFrame::SceneDirect {
                    scene: Arc::new(RecordedSceneFrame {
                        frame_index: 0,
                        items: Vec::new(),
                    }),
                    damage: Vec::new(),
                    viewport: Size {
                        width: 100.0,
                        height: 100.0,
                    },
                    scale_factor: 1.0,
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.present_frame(WindowId(42), test_frame(4, 4)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.present_frame(WindowId(42), test_frame(0, 0)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn win32_surface_translate_ignores_unknown_window_and_tracks_resize_and_input() {
        let mut surface = Win32Surface::default();
        surface.translate(ffi::RawEvent {
            id: 777,
            kind: ffi::RawKind::Resize {
                width: 640,
                height: 480,
                dpi: 192,
            },
        });
        assert!(surface.core.drain_events().is_empty());

        let spec = WindowSpec::new("win32", 320, 240);
        let id = surface.core.insert_window(0x1234, &spec, false);
        let _ = surface.core.drain_events();

        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Resize {
                width: 1200,
                height: 900,
                dpi: 144,
            },
        });
        // Minimized 0x0 resize must not clobber logical window dimensions.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Resize {
                width: 0,
                height: 0,
                dpi: 144,
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::KeyDown {
                key: 0x0D,
                modifiers: KeyModifiers(
                    KeyModifiers::SHIFT
                        | KeyModifiers::CTRL
                        | KeyModifiers::ALT
                        | KeyModifiers::META,
                ),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Down {
                x: 15.0,
                y: 30.0,
                button: PointerButton::Primary,
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Char { ch: '\n' },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Char { ch: 'A' },
        });

        assert_eq!(
            Surface::size(&surface, id),
            Some(Size {
                width: 800.0,
                height: 600.0,
            })
        );
        assert_eq!(surface.scale_factor(id), Some(1.5));
        let full_mods = KeyModifiers(
            KeyModifiers::SHIFT | KeyModifiers::CTRL | KeyModifiers::ALT | KeyModifiers::META,
        );
        assert_eq!(surface.last_modifiers(), full_mods);
        assert_eq!(surface.last_pointer_button(), Some(PointerButton::Primary));
        assert_eq!(
            surface.take_pointer_button_events(),
            vec![(id, PointerButton::Primary, 10.0, 20.0, true)]
        );
        assert_eq!(
            surface.take_key_modifier_events(),
            vec![(id, Some(NativeKey::Enter), full_mods, true)]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::Resized {
                    id,
                    width: 800,
                    height: 600,
                    scale_factor: 1.5,
                },
                ShellEvent::TextInput {
                    id,
                    text: "A".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn win32_surface_ime_commit_suppresses_spurious_cancel_and_empty_preedit_clears() {
        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("ime", 320, 240);
        let id = surface.core.insert_window(0x1234, &spec, true);
        let _ = surface.core.drain_events();

        // Normal commit followed by WM_IME_ENDCOMPOSITION must NOT emit Cancel.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: "zhong".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeCommit {
                text: "中".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("zhong".to_owned()),
                ImeEvent::Commit("中".to_owned()),
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id },
                ShellEvent::CompositionUpdated {
                    id,
                    text: "zhong".to_owned(),
                },
                ShellEvent::CompositionEnded {
                    id,
                    text: "中".to_owned(),
                },
            ]
        );

        // Backspacing the last preedit character clears preedit and emits Cancel.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: "a".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: String::new(),
            },
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("a".to_owned()),
                ImeEvent::Cancel,
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id },
                ShellEvent::CompositionUpdated {
                    id,
                    text: "a".to_owned(),
                },
                ShellEvent::CompositionCancelled { id },
            ]
        );

        // Uncommitted composition end emits Cancel.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![ImeEvent::Begin, ImeEvent::Cancel]
        );
    }

    #[test]
    fn win32_surface_ime_state_is_isolated_per_window_and_cleared_on_close() {
        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("ime-multi", 320, 240);
        let id_a = surface.core.insert_window(0x1001, &spec, true);
        let id_b = surface.core.insert_window(0x1002, &spec, false);
        let _ = surface.core.drain_events();

        // Commit on window A must not suppress Cancel on window B.
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImePreedit {
                text: "ni".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImeCommit {
                text: "你".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id_b.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id_b.0,
            kind: ffi::RawKind::ImeEnd,
        });
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImeEnd,
        });

        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("ni".to_owned()),
                ImeEvent::Commit("你".to_owned()),
                ImeEvent::Begin,
                ImeEvent::Cancel,
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id: id_a },
                ShellEvent::CompositionUpdated {
                    id: id_a,
                    text: "ni".to_owned(),
                },
                ShellEvent::CompositionEnded {
                    id: id_a,
                    text: "你".to_owned(),
                },
                ShellEvent::CompositionBegan { id: id_b },
                ShellEvent::CompositionCancelled { id: id_b },
            ]
        );

        assert!(surface.ime_states.contains_key(&id_a.0));
        assert!(surface.close(id_a).is_ok());
        assert!(!surface.ime_states.contains_key(&id_a.0));
        assert!(surface.ime_states.contains_key(&id_b.0));
    }

    #[test]
    fn win32_surface_empty_preedit_followed_by_ime_end_emits_single_cancel() {
        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("ime-empty", 320, 240);
        let id = surface.core.insert_window(0x2001, &spec, true);
        let _ = surface.core.drain_events();

        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: "a".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: String::new(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });

        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("a".to_owned()),
                ImeEvent::Cancel,
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id },
                ShellEvent::CompositionUpdated {
                    id,
                    text: "a".to_owned(),
                },
                ShellEvent::CompositionCancelled { id },
            ]
        );

        // Next composition must still emit Cancel when ended without commit.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![ImeEvent::Begin, ImeEvent::Cancel]
        );
    }

    #[test]
    fn win32_surface_map_key_and_auth_setters_gate_capabilities() {
        assert_eq!(map_key(0x08), Some(NativeKey::Backspace));
        assert_eq!(map_key(0x09), Some(NativeKey::Tab));
        assert_eq!(map_key(0x0D), Some(NativeKey::Enter));
        assert_eq!(map_key(0x1B), Some(NativeKey::Escape));
        assert_eq!(map_key(0x20), Some(NativeKey::Space));
        assert_eq!(map_key(0x23), Some(NativeKey::End));
        assert_eq!(map_key(0x24), Some(NativeKey::Home));
        assert_eq!(map_key(0x25), Some(NativeKey::ArrowLeft));
        assert_eq!(map_key(0x26), Some(NativeKey::ArrowUp));
        assert_eq!(map_key(0x27), Some(NativeKey::ArrowRight));
        assert_eq!(map_key(0x28), Some(NativeKey::ArrowDown));
        assert_eq!(map_key(0x2E), Some(NativeKey::Delete));
        assert_eq!(map_key(0xFF), None);

        let mut surface = Win32Surface::default();
        let req = FileDialogRequest {
            title: "Open".to_owned(),
            allow_multiple: false,
            extensions: Vec::new(),
        };
        assert!(matches!(
            surface.open_file_dialog(WindowId(1), &req),
            Err(FormaError::CapabilityDenied { .. })
        ));
        surface.set_file_dialog_authorized(true);
        assert!(matches!(
            surface.open_file_dialog(WindowId(1), &req),
            Err(FormaError::InvalidOperation { .. })
        ));
        surface.set_file_dialog_authorized(false);
        assert!(matches!(
            surface.open_file_dialog(WindowId(1), &req),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let spec = WindowSpec::new("auth", 320, 240);
        let id = surface.core.insert_window(0x1234, &spec, true);
        surface.set_clipboard_authorized(false);
        assert_eq!(surface.read_clipboard(id), None);
        assert!(matches!(
            surface.write_clipboard(id, "hello"),
            Err(FormaError::CapabilityDenied { .. })
        ));
        surface.set_clipboard_authorized(true);
        // Closed windows must be rejected cleanly by DWM and title/redraw APIs.
        assert!(surface.close(id).is_ok());
        assert!(matches!(
            surface.set_backdrop(id, NativeBackdrop::Acrylic),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_dark_titlebar(id, false),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn win32_surface_menu_command_and_env_events_drain_in_order() {
        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("menu-env", 320, 240);
        let id = surface.core.insert_window(0x3001, &spec, true);
        let _ = surface.core.drain_events();

        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::MenuCommand {
                command_id: "file.open".to_owned(),
            },
        });
        assert_eq!(surface.take_menu_commands(), vec!["file.open".to_owned()]);
        assert!(surface.take_menu_commands().is_empty());

        for idx in 0..(MAX_ENV_EVENT_QUEUE + 3) {
            push_bounded_fifo(
                &mut surface.env_events,
                EnvironmentEvent::Signal(forma_kernel::EnvironmentSignal::ReducedMotionChanged(
                    idx % 2 == 0,
                )),
                MAX_ENV_EVENT_QUEUE,
            );
        }
        let drained = surface.take_environment_events();
        assert_eq!(drained.len(), MAX_ENV_EVENT_QUEUE);
        assert!(surface.take_environment_events().is_empty());
    }

    #[test]
    fn win32_surface_apply_menu_rejects_unknown_window() {
        let mut surface = Win32Surface::default();
        let tree = CommandTree {
            root_label: "App".to_owned(),
            items: vec![forma_kernel::CommandItem::leaf("q", "Quit", true)],
        };
        assert!(matches!(
            surface.apply_menu(WindowId(77), &tree),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn win32_surface_apply_accesskit_and_semantic_actions_roundtrip() {
        use forma_kernel::{AccessibilityTree, NodeId, Role};

        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("uia-surface", 320, 240);
        let id = surface.core.insert_window(0x4001, &spec, true);
        surface.open_windows.insert(id.0, 0x4001);

        let mut tree = AccessibilityTree::default();
        let n1 = NodeId {
            index: 1,
            generation: 5,
        };
        let packed1 = (u64::from(n1.index) << 32) | u64::from(n1.generation);
        tree.register(n1, Role::Button, "Run").unwrap();
        tree.set_focus(Some(n1)).unwrap();
        let bytes = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);

        surface.apply_accesskit(&bytes).expect("apply valid v3");
        assert_eq!(surface.accessibility_elements().len(), 1);
        assert_eq!(surface.accessibility_elements()[0].name, "Run");
        assert_eq!(surface.accessibility_focus(), Some(packed1));

        surface.push_semantic_action(packed1, AxAction::Press);
        surface.push_semantic_action((99u64 << 32) | 1, AxAction::Press);
        assert_eq!(
            surface.take_semantic_actions(&[packed1]),
            vec![(n1, AxAction::Press)]
        );
        assert!(surface.take_semantic_actions(&[packed1]).is_empty());

        // Closing the final open window clears stale AX elements.
        assert!(surface.close(id).is_ok());
        assert!(surface.accessibility_elements().is_empty());
        assert_eq!(surface.accessibility_focus(), None);
    }

    #[test]
    fn win32_surface_per_window_ime_caret_rect_is_isolated_across_lifecycle() {
        let mut surface = Win32Surface::new().expect("Win32Surface::new");
        let w1 = surface
            .open(&WindowSpec::new("IME Window 1", 320, 240))
            .expect("open w1");
        let w2 = surface
            .open(&WindowSpec::new("IME Window 2", 320, 240))
            .expect("open w2");
        let hwnd1 = surface.handle(w1).expect("hwnd1");
        let hwnd2 = surface.handle(w2).expect("hwnd2");
        surface.pump_os();
        // Reset focus deterministically so the fallback path exercises default_ime_cursor_rect.
        surface.translate(ffi::RawEvent {
            id: w1.0,
            kind: ffi::RawKind::Focus { focused: false },
        });
        surface.translate(ffi::RawEvent {
            id: w2.0,
            kind: ffi::RawKind::Focus { focused: false },
        });

        let default_rect = ImeCursorRect {
            x: 10.0,
            y: 20.0,
            width: 2.0,
            height: 14.0,
        };
        let rect1 = ImeCursorRect {
            x: 110.0,
            y: 120.0,
            width: 2.0,
            height: 16.0,
        };
        let rect2 = ImeCursorRect {
            x: 210.0,
            y: 220.0,
            width: 2.0,
            height: 18.0,
        };
        let rect2_focused = ImeCursorRect {
            x: 310.0,
            y: 320.0,
            width: 2.0,
            height: 20.0,
        };

        surface.update_ime_caret_rect(default_rect);
        assert_eq!(ffi::default_ime_cursor_rect_for_test(), Some(default_rect));
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd1), None);
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd2), None);

        surface
            .update_window_ime_caret_rect(w1, rect1)
            .expect("set w1 rect");
        surface
            .update_window_ime_caret_rect(w2, rect2)
            .expect("set w2 rect");
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd1), Some(rect1));
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd2), Some(rect2));
        assert_eq!(ffi::default_ime_cursor_rect_for_test(), Some(default_rect));

        // Focused update routes to the focused HWND without touching the other HWND or default.
        surface.translate(ffi::RawEvent {
            id: w2.0,
            kind: ffi::RawKind::Focus { focused: true },
        });
        surface.update_ime_caret_rect(rect2_focused);
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd1), Some(rect1));
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd2), Some(rect2_focused));
        assert_eq!(ffi::default_ime_cursor_rect_for_test(), Some(default_rect));

        // Closing w1 clears only w1; w2 and default remain intact.
        surface.close(w1).expect("close w1");
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd1), None);
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd2), Some(rect2_focused));
        assert_eq!(ffi::default_ime_cursor_rect_for_test(), Some(default_rect));
        assert!(matches!(
            surface.update_window_ime_caret_rect(w1, rect1),
            Err(FormaError::InvalidOperation { .. })
        ));

        // Closing the final window clears both its entry and the default fallback rect.
        surface.close(w2).expect("close w2");
        assert_eq!(ffi::ime_cursor_rect_for_window(hwnd2), None);
        assert_eq!(ffi::default_ime_cursor_rect_for_test(), None);
    }

    #[test]
    fn win32_vsync_driver_new_reports_valid_refresh_hz() {
        use crate::VsyncDriver;

        let driver = Win32VsyncDriver::new();
        assert!(driver.target_refresh_hz().is_finite() && driver.target_refresh_hz() > 0.0);
    }

    #[test]
    fn surface_poll_drives_vsync_driver_mut_without_blocking() {
        let mut surface = Win32Surface::new().expect("win32 surface init");
        let _ = surface.poll();
        let ts = surface.last_vsync_ns();
        assert!(ts.is_none_or(|v| v > 0));
    }

    #[test]
    fn win32_dwm_backdrop_error_propagates_from_chrome_and_bridge() {
        use crate::shell::OsShell;

        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("dwm-err", 120, 80);
        // Invalid HWND 0 causes `DwmExtendFrameIntoClientArea` to fail with a negative HRESULT.
        let id = surface.core.insert_window(0, &spec, true);
        let chrome = forma_kernel::WindowChromeSpec {
            backdrop: NativeBackdrop::Mica,
            ..forma_kernel::WindowChromeSpec::with_title("dwm-err")
        };
        let err = surface
            .apply_window_chrome(id, &chrome)
            .expect_err("apply_window_chrome must propagate DWM failure");
        assert!(matches!(err, FormaError::InvalidOperation { .. }));

        let bridge = crate::win32::Win32ShellBridge::default();
        bridge.set_active_window(Some(id));
        forma_kernel::OsShellBridge::attach_compositor_backdrop(
            &bridge,
            forma_kernel::Rect {
                x: 0.0,
                y: 0.0,
                width: 120.0,
                height: 80.0,
            },
            8.0,
            NativeBackdrop::Acrylic,
        );
        bridge.drain_into(&mut surface);
        let recorded = bridge.take_shell_errors();
        assert_eq!(
            recorded.len(),
            1,
            "bridge must record DWM failure: {recorded:?}"
        );
        assert!(bridge.take_shell_errors().is_empty());
    }

    #[test]
    fn win32_tray_hotkey_guard_rejects_zero_hwnd_and_drains_shell_events() {
        use crate::shell::{GlobalHotkeySpec, OsShell, ShellEvent as OsShellEvent};

        let mut surface = Win32Surface::default();
        assert!(matches!(
            ffi::register_global_hotkey(0, 1, "Ctrl+K"),
            Err(FormaError::InvalidOperation { ref reason }) if reason.contains("hwnd == 0")
        ));
        assert!(matches!(
            surface.register_global_hotkey(&GlobalHotkeySpec {
                shortcut: "Ctrl+K".to_owned(),
            }),
            Err(FormaError::InvalidOperation { .. })
        ));
        // Synthetic tray + menu item mapping routed through `OsShell::drain_shell_events()`.
        surface.tray_items.insert(7, (0x1234, 7));
        surface.tray_menu_item_ids.insert((7, 1), 99);
        surface.hotkey_items.insert(11, (0x1234, 11));
        ffi::push_tray_and_hotkey_events_for_test(7, 1, 11);
        let drained = surface.drain_shell_events();
        assert_eq!(
            drained,
            vec![
                OsShellEvent::GlobalHotkeyTriggered { hotkey_id: 11 },
                OsShellEvent::TrayActivated { tray_id: 7 },
                OsShellEvent::MenuItemTriggered {
                    tray_id: 7,
                    item_id: 99,
                },
            ]
        );
        assert!(surface.drain_shell_events().is_empty());

        // Replacing a tray menu clears stale `(handle_id, command_id) -> item_id` mappings,
        // allocates internal HMENU command IDs strictly inside WIN32_TRAY_CMD_MIN..=MAX,
        // preserves legacy caller IDs on both shell and tray event paths, and reclaims old IDs.
        surface
            .set_tray_menu(7, vec![(2, "New".to_owned())])
            .expect("replace tray menu");
        assert!(!surface.tray_menu_item_ids.contains_key(&(7, 1)));
        assert!(!surface.tray_menu_item_ids.contains_key(&(7, 2)));
        let allocated_ids = surface
            .tray_cmd_ids_by_handle
            .get(&7)
            .expect("allocated tray ids")
            .clone();
        assert_eq!(allocated_ids.len(), 1);
        let internal_cmd = allocated_ids[0];
        assert!(
            (crate::win32::decode::WIN32_TRAY_CMD_MIN..=crate::win32::decode::WIN32_TRAY_CMD_MAX)
                .contains(&internal_cmd)
        );
        assert_eq!(
            surface
                .tray_menu_item_ids
                .get(&(7, u32::from(internal_cmd)))
                .copied(),
            Some(2)
        );

        ffi::push_tray_and_hotkey_events_for_test(7, u32::from(internal_cmd), 11);
        let drained_legacy = surface.drain_shell_events();
        assert_eq!(
            drained_legacy,
            vec![
                OsShellEvent::GlobalHotkeyTriggered { hotkey_id: 11 },
                OsShellEvent::TrayActivated { tray_id: 7 },
                OsShellEvent::MenuItemTriggered {
                    tray_id: 7,
                    item_id: 2,
                },
            ]
        );
        let tray_events = surface.take_tray_events();
        assert!(
            tray_events.contains(&crate::win32::decode::Win32TrayEvent::MenuCommand {
                uid: 7,
                command_id: 2,
            })
        );

        // Replacing again reclaims the previous internal HMENU command ID.
        surface
            .set_tray_menu(7, vec![(3, "Newer".to_owned())])
            .expect("replace tray menu again");
        assert_eq!(
            surface.tray_cmd_ids_by_handle.get(&7).map(Vec::as_slice),
            Some(&[crate::win32::decode::WIN32_TRAY_CMD_MIN][..])
        );
        assert_eq!(
            surface
                .tray_menu_item_ids
                .get(&(7, u32::from(crate::win32::decode::WIN32_TRAY_CMD_MIN)))
                .copied(),
            Some(3)
        );
        surface.reclaim_tray_cmd_ids(7);
        assert!(!surface.tray_cmd_ids_by_handle.contains_key(&7));
        assert!(surface.tray_menu_item_ids.is_empty());
    }
}

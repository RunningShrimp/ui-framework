//! 轻量 Linux Wayland 桌面后端骨架与 `wl_shm` 双缓冲状态机（零 `unsafe`，零 GTK4/GLib/Pango 链接，`SPEC-V3-02-R5`）。
//!
//! 职责边界：
//! - 全部核心协议状态、`wl_shm` 缓冲生命周期、脏区追踪、`zwp_text_input_v3` IME 桥接、
//!   有界剪贴板与 AT-SPI2 反向动作分派均为纯安全 Rust，可在所有宿主平台直接编译与单测；
//! - 在真实 Wayland compositor（`WAYLAND_DISPLAY` 存在且接入原生 socket 传输）前，
//!   [`WaylandWindowSurface::connect_display`] 显式返回 [`FormaError::CapabilityDenied`]，
//!   绝不伪造成功（实机 RSS `< 40 MB` 实测标记 `pending-hardware`）。

use forma_kernel::{
    FileDialogRequest, FormaError, KeyModifiers, NodeId, PointerButton, Rect, TouchBatch,
};
use forma_runtime::{
    AxAction, ImeCursorRect, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::ImeBridgeState;
use crate::VsyncScheduler;
use crate::common::blit::checked_packed_rgba_frame;
use crate::common::surface_core::SurfaceCore;

/// Wayland 全局协议绑定状态（`wl_compositor` / `xdg_wm_base` / `wl_seat` / `zwp_text_input_v3` / `wl_data_device_manager`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaylandProtocolState {
    /// `wl_compositor` 已绑定。
    pub compositor: bool,
    /// `xdg_wm_base` 已绑定。
    pub xdg_wm_base: bool,
    /// `wl_seat` 已绑定。
    pub seat: bool,
    /// `zwp_text_input_v3` 已绑定。
    pub text_input_v3: bool,
    /// `wl_data_device_manager` 已绑定。
    pub data_device_manager: bool,
    /// 逻辑宽度（dp）。
    pub logical_width: u32,
    /// 逻辑高度（dp）。
    pub logical_height: u32,
    /// 缓冲缩放倍率（`>= 1`）。
    pub scale_factor: u32,
}

impl WaylandProtocolState {
    /// 构造默认已就绪的桌面协议绑定快照。
    #[must_use]
    pub const fn desktop_defaults(width: u32, height: u32, scale_factor: u32) -> Self {
        Self {
            compositor: true,
            xdg_wm_base: true,
            seat: true,
            text_input_v3: true,
            data_device_manager: true,
            logical_width: if width == 0 { 1 } else { width },
            logical_height: if height == 0 { 1 } else { height },
            scale_factor: if scale_factor == 0 { 1 } else { scale_factor },
        }
    }

    /// 计算物理像素尺寸 `(width * scale, height * scale)`（饱和防溢出）。
    #[must_use]
    pub const fn physical_size(self) -> (u32, u32) {
        let scale = if self.scale_factor == 0 {
            1
        } else {
            self.scale_factor
        };
        (
            self.logical_width.saturating_mul(scale),
            self.logical_height.saturating_mul(scale),
        )
    }

    /// 核心显示协议是否完备。
    #[must_use]
    pub const fn is_ready(self) -> bool {
        self.compositor && self.xdg_wm_base
    }
}

/// 轻量 `wl_shm` 像素缓冲生命周期与脏区队列（无 GTK4/GLib/Pango 依赖）。
#[derive(Debug, Default)]
pub struct WaylandShmBuffer {
    width: u32,
    height: u32,
    stride: usize,
    pixels: Vec<u8>,
    damage: Vec<Rect>,
    commit_count: u64,
}

impl WaylandShmBuffer {
    /// 构造指定物理像素尺寸的 SHM 缓冲。
    ///
    /// # Errors
    /// 尺寸为 0 或字节数溢出时返回 [`FormaError::InvalidOperation`]。
    pub fn new(width: u32, height: u32) -> Result<Self, FormaError> {
        let mut buf = Self::default();
        buf.resize(width, height)?;
        Ok(buf)
    }

    /// 重新分配缓冲尺寸并清空旧脏区（保留已分配容量以减少堆抖动）。
    ///
    /// # Errors
    /// 尺寸为 0 或字节数溢出时返回 [`FormaError::InvalidOperation`]。
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        let stride = usize::try_from(width)
            .ok()
            .and_then(|w| w.checked_mul(4))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland SHM stride overflow".to_owned(),
            })?;
        let total = usize::try_from(height)
            .ok()
            .and_then(|h| stride.checked_mul(h))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland SHM buffer size overflow".to_owned(),
            })?;
        if width == 0 || height == 0 {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland SHM dimensions must be non-zero".to_owned(),
            });
        }
        self.width = width;
        self.height = height;
        self.stride = stride;
        self.pixels.resize(total, 0);
        self.damage.clear();
        Ok(())
    }

    /// 上传一帧 RGBA8 像素并记录脏区。
    ///
    /// # Errors
    /// 输入帧尺寸/字节长度非法时返回 [`FormaError::InvalidOperation`]。
    pub fn commit_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        damage: &[Rect],
    ) -> Result<(), FormaError> {
        let (stride, expected) = checked_packed_rgba_frame("Wayland", width, height, rgba.len())?;
        if self.width != width || self.height != height || self.stride != stride {
            self.resize(width, height)?;
        }
        self.pixels[..expected].copy_from_slice(&rgba[..expected]);
        if damage.is_empty() {
            self.damage.push(Rect {
                x: 0.0,
                y: 0.0,
                width: width as f32,
                height: height as f32,
            });
        } else {
            self.damage.extend_from_slice(damage);
        }
        self.commit_count = self.commit_count.saturating_add(1);
        Ok(())
    }

    /// 取走待提交给 `wl_surface.damage_buffer` 的脏矩形。
    pub fn take_damage(&mut self) -> Vec<Rect> {
        core::mem::take(&mut self.damage)
    }

    /// 当前物理像素尺寸。
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 当前行字节跨距。
    #[must_use]
    pub const fn stride(&self) -> usize {
        self.stride
    }

    /// 缓冲字节总数。
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.pixels.len()
    }

    /// 累计提交帧数。
    #[must_use]
    pub const fn commit_count(&self) -> u64 {
        self.commit_count
    }
}

/// 轻量 Wayland 窗口表面（无 GTK4/GLib/Pango 链接，默认回退 `wl_shm` 呈现）。
pub struct WaylandWindowSurface {
    core: SurfaceCore<WaylandShmBuffer>,
    protocol: WaylandProtocolState,
    ime: ImeBridgeState,
    vsync: VsyncScheduler,
    last_modifiers: KeyModifiers,
    last_pointer_button: Option<PointerButton>,
    active_touches: TouchBatch,
    clipboard: Option<String>,
    clipboard_authorized: bool,
    file_dialog_authorized: bool,
    pending_ax_actions: Vec<(NodeId, AxAction)>,
    pending_ime_events: Vec<ImeEvent>,
}

impl Default for WaylandWindowSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl WaylandWindowSurface {
    /// 构造轻量 Wayland 表面（无 GTK4 符号依赖）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: SurfaceCore::new(),
            protocol: WaylandProtocolState::default(),
            ime: ImeBridgeState::new(),
            vsync: VsyncScheduler::new(60),
            last_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            active_touches: TouchBatch::new(),
            clipboard: None,
            clipboard_authorized: true,
            file_dialog_authorized: false,
            pending_ax_actions: Vec::new(),
            pending_ime_events: Vec::new(),
        }
    }

    /// 尝试连接真实 Wayland compositor；当前容器/无 socket 环境下显式返回 [`FormaError::CapabilityDenied`]。
    ///
    /// # Errors
    /// 未检测到 `WAYLAND_DISPLAY` 或尚未接入原生 Wayland socket 传输时返回 [`FormaError::CapabilityDenied`]。
    pub fn connect_display() -> Result<Self, FormaError> {
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        if display.is_empty() {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WAYLAND_DISPLAY is unset; Wayland compositor unavailable",
            ));
        }
        Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            format!("Wayland socket transport pending-hardware for display '{display}'"),
        ))
    }

    /// 当前协议绑定状态快照。
    #[must_use]
    pub const fn protocol_state(&self) -> WaylandProtocolState {
        self.protocol
    }

    /// 更新 `zwp_text_input_v3` 预编辑文本（空串取消组合并保持 Undo 干净）。
    pub fn push_ime_preedit(&mut self, text: &str, cursor_utf16: u32) {
        let ev = self.ime.set_preedit(text, cursor_utf16);
        self.pending_ime_events.push(ev);
    }

    /// 提交 `zwp_text_input_v3` 最终文本。
    pub fn push_ime_commit(&mut self, text: &str) {
        let ev = self.ime.commit(text);
        self.pending_ime_events.push(ev);
    }

    /// 更新候选窗光标矩形（`zwp_text_input_v3.set_cursor_rectangle`）。
    pub fn update_ime_caret_rect(&mut self, rect: ImeCursorRect) {
        self.ime.set_cursor_rect(rect);
    }

    /// 排空 IME 事件队列。
    #[must_use]
    pub fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        core::mem::take(&mut self.pending_ime_events)
    }

    /// 注入键盘修饰键快照。
    pub fn set_modifiers(&mut self, modifiers: KeyModifiers) {
        self.last_modifiers = modifiers;
    }

    /// 最近一次修饰键位掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.last_modifiers
    }

    /// 注入指针按键快照。
    pub fn set_pointer_button(&mut self, button: PointerButton) {
        self.last_pointer_button = Some(button);
    }

    /// 最近一次指针按键。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    /// 更新有界多指触控快照（最多 10 点）。
    pub fn set_touch_batch(&mut self, batch: TouchBatch) {
        self.active_touches = batch;
    }

    /// 最近一次触控快照。
    #[must_use]
    pub const fn active_touches(&self) -> TouchBatch {
        self.active_touches
    }

    /// 读取剪贴板文本（受授权开关保护）。
    #[must_use]
    pub fn read_clipboard(&self) -> Option<String> {
        self.clipboard_authorized
            .then(|| self.clipboard.clone())
            .flatten()
    }

    /// 写入剪贴板文本（强制授权与 `<= 4 MiB` 上限校验）。
    ///
    /// # Errors
    /// 未授权或载荷超限时返回 [`FormaError`]。
    pub fn write_clipboard(&mut self, text: &str) -> Result<(), FormaError> {
        crate::guard_clipboard_write(self.clipboard_authorized, text)?;
        self.clipboard = Some(text.to_owned());
        Ok(())
    }

    /// 设置剪贴板授权状态。
    pub fn set_clipboard_authorized(&mut self, authorized: bool) {
        self.clipboard_authorized = authorized;
    }

    /// 打开 XDG Portal 文件对话框（默认拒绝未授权上下文）。
    ///
    /// # Errors
    /// 未授权或当前无 Portal 会话时返回 [`FormaError::CapabilityDenied`]。
    pub fn open_file_dialog(&self, req: &FileDialogRequest) -> Result<Vec<String>, FormaError> {
        crate::guard_file_dialog(self.file_dialog_authorized, req)?;
        Err(forma_runtime::capability_denied(
            "file_dialog",
            "XDG desktop portal transport pending-hardware",
        ))
    }

    /// 接收 AT-SPI2 `Action::DoAction` 反向调用并过滤过期节点 ID。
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

    /// 按 Wayland 帧回调节拍检查是否应提交下一帧。
    #[must_use]
    pub const fn should_present(&self, now_ns: u64) -> bool {
        self.vsync.should_present(now_ns)
    }

    /// 标记帧提交时间戳并返回下一理想截止时间。
    pub fn mark_presented(&mut self, now_ns: u64) -> u64 {
        self.vsync.mark_presented(now_ns)
    }

    /// 调整指定窗口 SHM 缓冲与逻辑尺寸。
    ///
    /// # Errors
    /// 窗口不存在或尺寸非法时返回 [`FormaError::InvalidOperation`]。
    pub fn resize_window(
        &mut self,
        id: WindowId,
        width: u32,
        height: u32,
        scale_factor: u32,
    ) -> Result<(), FormaError> {
        let scale = scale_factor.max(1);
        let entry = self
            .core
            .get_mut(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("Wayland window {id:?} not open"),
            })?;
        let phys_w = width.max(1).saturating_mul(scale);
        let phys_h = height.max(1).saturating_mul(scale);
        entry.handle.resize(phys_w, phys_h)?;
        entry.width = width.max(1);
        entry.height = height.max(1);
        entry.scale_factor = scale as f32;
        let (resized_w, resized_h, resized_scale) = (entry.width, entry.height, entry.scale_factor);
        self.protocol = WaylandProtocolState::desktop_defaults(width, height, scale);
        self.core.push_event(ShellEvent::Resized {
            id,
            width: resized_w,
            height: resized_h,
            scale_factor: resized_scale,
        });
        Ok(())
    }

    /// 取走指定窗口挂起的脏区矩形（供 `wl_surface.damage_buffer` 消费）。
    pub fn take_window_damage(&mut self, id: WindowId) -> Vec<Rect> {
        self.core
            .get_mut(id)
            .map(|w| w.handle.take_damage())
            .unwrap_or_default()
    }
}

impl Surface for WaylandWindowSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let scale = spec.scale_factor.round().max(1.0) as u32;
        let phys_w = spec.width.max(1).saturating_mul(scale);
        let phys_h = spec.height.max(1).saturating_mul(scale);
        let shm = WaylandShmBuffer::new(phys_w, phys_h)?;
        self.protocol = WaylandProtocolState::desktop_defaults(spec.width, spec.height, scale);
        Ok(self.core.insert_window(shm, spec, true))
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self.core.close_window(id);
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "Wayland")?;
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "Wayland")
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
        PlatformCapabilities::PRESENT_PIXELS
            | PlatformCapabilities::MULTI_WINDOW
            | PlatformCapabilities::IME
            | PlatformCapabilities::CLIPBOARD
            | PlatformCapabilities::ACCESSIBILITY
    }
}

impl PresentTarget for WaylandWindowSurface {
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
                return Err(forma_runtime::capability_denied(
                    "platform.linux.wayland",
                    "WaylandWindowSurface falls back to wl_shm when GPU compositor is unavailable",
                ));
            }
        };
        let entry = self
            .core
            .get_mut(window)
            .filter(|w| w.open)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("Wayland window {window:?} not open"),
            })?;
        entry
            .handle
            .commit_rgba(&pixels.rgba, pixels.width, pixels.height, &damage)?;
        if damage.is_empty() {
            Ok(PresentOutcome::PresentedFull)
        } else {
            Ok(PresentOutcome::PresentedPartial {
                rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::PixelBuffer;

    use super::*;

    #[test]
    fn wayland_shm_buffer_lifecycle_and_resize_zero_panic() {
        let mut surface = WaylandWindowSurface::new();
        let mut spec = WindowSpec::new("wayland-test", 100, 50);
        spec.scale_factor = 1.0;
        let id = surface.open(&spec).unwrap();
        assert!(surface.protocol_state().is_ready());
        assert_eq!(surface.protocol_state().physical_size(), (100, 50));

        // Resize to 2x HiDPI 120x60 -> 240x120 physical pixels.
        surface.resize_window(id, 120, 60, 2).unwrap();
        assert_eq!(surface.protocol_state().physical_size(), (240, 120));

        let damage_rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 15.0,
        };
        let frame = PixelBuffer {
            width: 240,
            height: 120,
            rgba: vec![0xAA; 240 * 120 * 4],
        };
        let outcome = surface
            .present_frame(
                id,
                PresentFrame::CpuPixels {
                    pixels: Arc::new(frame),
                    damage: vec![damage_rect],
                },
            )
            .unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedPartial { rects: 1 });
        assert_eq!(surface.take_window_damage(id), vec![damage_rect]);
        assert!(surface.take_window_damage(id).is_empty());

        surface.close(id).unwrap();
        assert!(!surface.is_open(id));
    }

    #[test]
    fn wayland_clipboard_ime_and_atspi_reverse_actions_behave_safely() {
        let mut surface = WaylandWindowSurface::new();
        surface.write_clipboard("你好 Wayland").unwrap();
        assert_eq!(surface.read_clipboard().as_deref(), Some("你好 Wayland"));

        let oversized = "z".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
        assert!(matches!(
            surface.write_clipboard(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(surface.read_clipboard().as_deref(), Some("你好 Wayland"));

        surface.push_ime_preedit("zhong", 5);
        surface.push_ime_commit("中");
        surface.push_ime_preedit("ni", 2);
        surface.push_ime_preedit("", 0);
        let events = surface.take_ime_events();
        assert_eq!(events.last(), Some(&ImeEvent::Cancel));

        let live = [(2u64 << 32) | 5];
        assert!(surface.handle_atspi_action(live[0], 0, &live));
        assert!(!surface.handle_atspi_action((9u64 << 32) | 1, 0, &live));
        assert_eq!(surface.take_semantic_actions().len(), 1);
    }

    #[test]
    fn wayland_connect_display_never_fakes_ok_without_socket() {
        assert!(matches!(
            WaylandWindowSurface::connect_display(),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}

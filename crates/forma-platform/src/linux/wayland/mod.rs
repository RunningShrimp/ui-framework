//! 轻量 Linux Wayland 桌面后端（基于 `wayland-client 0.31` + `wayland-protocols 0.32`）。
//!
//! 职责边界：
//! - `unsafe` 严格隔离于 `wayland/ffi.rs`（ADR-018）：仅用于从 `client_system` `wayland-client`
//!   提取原始 `(wl_display, wl_surface)` 指针并挂接 `GpuWindowBackend`；其余协议通信与状态机保持零 `unsafe`；
//! - `wl_shm` 双缓冲通过 `XDG_RUNTIME_DIR` 下创建后立即 `unlink` 的匿名临时文件 + `std::io::{Seek, Write}` 实现；
//! - 协议状态机（`WaylandConfigureState` / `WaylandSeatState` / `WaylandScaleState` / `WaylandPopupStack` /
//!   `DoubleBufferTracker` / `resolve_wayland_socket_path` / `validate_xdg_runtime_dir`）、`wl_shm` 缓冲生命周期、
//!   `zwp_text_input_v3` IME 桥接、有界剪贴板与 AT-SPI2 反向动作分派在所有宿主平台均可编译与单测；
//! - 未配置 `WAYLAND_DISPLAY`、socket 不可达、缺少必需全局协议或未启用
//!   `target_os = "linux" + linux-wayland` 时，[`WaylandWindowSurface::connect_display`]
//!   显式返回 [`FormaError::CapabilityDenied`]，绝不伪造成功。

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
mod ffi;
#[cfg(all(not(target_arch = "wasm32"), not(target_env = "ohos")))]
pub mod hybrid;
mod state;
#[cfg(test)]
mod tests;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
mod wire;

pub use state::{
    WaylandDeleteSurrounding, WaylandPopupAnchor, WaylandPopupGravity, WaylandPopupSpec,
    WaylandResizeEdge,
};

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use forma_kernel::{
    ClipboardPayload, DragDropEvent, FileDialogRequest, FormaError, KeyModifiers, NodeId,
    PointerButton, Rect, TouchBatch,
};
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    AxAction, ImeCursorRect, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::ImeBridgeState;
use crate::VsyncScheduler;
use crate::common::blit::checked_packed_rgba_frame;
use crate::common::surface_core::SurfaceCore;

use state::{WaylandFramePacer, WaylandSeatState, resolve_wayland_socket_path};

/// 仅在 wire 提交成功后更新本地 SHM 元数据与 `commit_count`，并清空脏区防无界增长（零像素副本）。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
fn record_shm_commit_after_wire(
    shm: &mut WaylandShmBuffer,
    rgba: &[u8],
    width: u32,
    height: u32,
    damage: &[Rect],
    wire_result: Result<(), FormaError>,
) -> Result<(), FormaError> {
    wire_result?;
    shm.commit_rgba_with_damage(rgba, width, height, damage, false)
}

#[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
fn scene_direct_present_outcome(
    skipped_before: u64,
    skipped_after: u64,
    damage_len: usize,
) -> PresentOutcome {
    if skipped_after > skipped_before {
        PresentOutcome::SkippedStatic
    } else if damage_len == 0 {
        PresentOutcome::PresentedFull
    } else {
        PresentOutcome::PresentedPartial {
            rects: u32::try_from(damage_len).unwrap_or(u32::MAX),
        }
    }
}

/// 在懒附着 GPU 后端时回放已缓存字体；若某条字体被后端拒绝，则将其从缓存驱逐，
/// 防止后续 `SceneDirect` 帧无限陷入 attach -> fail -> drop 循环。
#[cfg(any(
    all(target_os = "linux", feature = "linux-wayland", feature = "gpu"),
    test
))]
fn replay_registered_fonts(
    registered_fonts: &mut BTreeMap<u64, std::sync::Arc<[u8]>>,
    mut register: impl FnMut(u64, std::sync::Arc<[u8]>) -> Result<(), FormaError>,
) -> Result<(), FormaError> {
    let mut failing_id = None;
    let mut first_err = None;
    for (&font_id, bytes) in registered_fonts.iter() {
        if let Err(err) = register(font_id, std::sync::Arc::clone(bytes)) {
            failing_id = Some(font_id);
            first_err = Some(err);
            break;
        }
    }
    if let Some(bad_id) = failing_id {
        registered_fonts.remove(&bad_id);
    }
    if let Some(err) = first_err {
        return Err(err);
    }
    Ok(())
}

/// Wayland 窗口装饰协商模式（`zxdg_decoration_manager_v1`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WaylandDecorationMode {
    /// 合成器未通告 `zxdg_decoration_manager_v1` 或尚未完成首次 `configure`。
    #[default]
    Unknown,
    /// 客户端自绘装饰（CSD）或合成器强制回退。
    ClientSide,
    /// 合成器托管装饰（SSD）。
    ServerSide,
}

/// Wayland 全局协议绑定状态（`wl_compositor` / `xdg_wm_base` / `wl_seat` / `zwp_text_input_v3` / `wl_data_device_manager` / `zxdg_decoration_manager_v1`）。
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
    /// `zxdg_decoration_manager_v1` 已绑定。
    pub decoration_manager: bool,
    /// `wp_fractional_scale_manager_v1` 已绑定。
    pub fractional_scale: bool,
    /// `wp_viewporter` 已绑定。
    pub viewporter: bool,
    /// `wp_cursor_shape_manager_v1` 已绑定。
    pub cursor_shape: bool,
    /// 协商后的窗口装饰模式。
    pub decoration_mode: WaylandDecorationMode,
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
            decoration_manager: true,
            fractional_scale: false,
            viewporter: false,
            cursor_shape: false,
            decoration_mode: WaylandDecorationMode::ServerSide,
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

/// 轻量 `wl_shm` 像素缓冲元数据与脏区队列（无 GTK4/GLib/Pango 依赖，零像素副本）。
#[derive(Debug, Default)]
pub struct WaylandShmBuffer {
    width: u32,
    height: u32,
    stride: usize,
    byte_len: usize,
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
        self.byte_len = total;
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
        self.commit_rgba_with_damage(rgba, width, height, damage, true)
    }

    fn commit_rgba_with_damage(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        damage: &[Rect],
        queue_damage: bool,
    ) -> Result<(), FormaError> {
        let (stride, expected) = checked_packed_rgba_frame("Wayland", width, height, rgba.len())?;
        if self.width != width
            || self.height != height
            || self.stride != stride
            || self.byte_len != expected
        {
            self.resize(width, height)?;
        }
        if queue_damage {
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
        } else {
            // Wire present already forwards damage directly; clear to avoid unbounded Vec growth.
            self.damage.clear();
        }
        self.commit_count = self.commit_count.saturating_add(1);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pending_damage_len(&self) -> usize {
        self.damage.len()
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
    pub const fn byte_len(&self) -> usize {
        self.byte_len
    }

    /// 累计提交帧数。
    #[must_use]
    pub const fn commit_count(&self) -> u64 {
        self.commit_count
    }
}

/// 轻量 Wayland 窗口表面（`wayland-client` + `xdg_shell`，支持零拷贝 `SceneDirect` 与双缓冲 `wl_shm` 回退）。
pub struct WaylandWindowSurface {
    core: SurfaceCore<WaylandShmBuffer>,
    protocol: WaylandProtocolState,
    // Drop-order invariant: `gpu_backends` MUST precede `wire` so wgpu surfaces drop before `wl_surface`/`Connection`.
    #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
    gpu_backends: BTreeMap<u64, (forma_render::GpuWindowBackend, (u16, u16))>,
    #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
    gpu_fallback_cpu: bool,
    #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
    consecutive_gpu_failures: u8,
    #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
    registered_fonts: BTreeMap<u64, Arc<[u8]>>,
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    wire: Option<wire::WaylandClient>,
    wire_frames_committed: u64,
    shm_bytes_written: u64,
    ime: ImeBridgeState,
    vsync: VsyncScheduler,
    clock_origin: Instant,
    #[cfg_attr(
        not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
        allow(dead_code)
    )]
    frame_pacers: BTreeMap<u64, WaylandFramePacer>,
    seat: WaylandSeatState,
    active_touches: TouchBatch,
    clipboard: Option<String>,
    clipboard_authorized: bool,
    file_dialog_authorized: bool,
    pending_ax_actions: Vec<(NodeId, AxAction)>,
    pending_ime_events: Vec<ImeEvent>,
    pending_delete_surrounding: VecDeque<(WindowId, WaylandDeleteSurrounding)>,
    pending_preedit_cursor_updates: VecDeque<(WindowId, Option<(u32, u32)>)>,
    preedit_cursor_range: Option<(u32, u32)>,
    chrome_specs: BTreeMap<u64, (forma_kernel::WindowChromeSpec, Vec<Rect>)>,
    #[cfg(feature = "linux-atspi")]
    atspi_bridge: Option<crate::linux::atspi_dbus::AtSpiDbusBridge>,
    #[cfg(feature = "linux-atspi")]
    atspi_tree: crate::linux::atspi_dbus::AtSpiTreeState,
    appearance: crate::linux::LinuxAppearanceState,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    appearance_listener: Option<crate::linux::portal::PortalAppearanceListener>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    tray_items: BTreeMap<u64, crate::linux::tray::StatusNotifierClient>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    pending_tray_events: VecDeque<crate::linux::tray::LinuxTrayEvent>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    hotkey_items: BTreeMap<u64, crate::linux::portal::PortalGlobalShortcutHandle>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    sni_watcher_available: bool,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    global_shortcuts_available: bool,
    pending_tray_removals: Arc<Mutex<Vec<u64>>>,
    pending_hotkey_removals: Arc<Mutex<Vec<u64>>>,
    pending_hotkey_triggers: VecDeque<u64>,
    pending_shell_events: VecDeque<crate::shell::ShellEvent>,
    #[cfg_attr(
        not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )),
        allow(dead_code)
    )]
    next_shell_id: u64,
}

impl Default for WaylandWindowSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl WaylandWindowSurface {
    /// 构造未连接的 Wayland 表面（`capabilities()` 为 [`PlatformCapabilities::NONE`]）。
    #[must_use]
    pub fn new() -> Self {
        crate::install_system_locale_provider();
        Self {
            core: SurfaceCore::new(),
            protocol: WaylandProtocolState::default(),
            #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
            gpu_backends: BTreeMap::new(),
            #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
            gpu_fallback_cpu: false,
            #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
            consecutive_gpu_failures: 0,
            #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
            registered_fonts: BTreeMap::new(),
            #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
            wire: None,
            wire_frames_committed: 0,
            shm_bytes_written: 0,
            ime: ImeBridgeState::new(),
            vsync: VsyncScheduler::new(60),
            clock_origin: Instant::now(),
            frame_pacers: BTreeMap::new(),
            seat: WaylandSeatState::new(),
            active_touches: TouchBatch::new(),
            clipboard: None,
            clipboard_authorized: true,
            file_dialog_authorized: false,
            pending_ax_actions: Vec::new(),
            pending_ime_events: Vec::new(),
            pending_delete_surrounding: VecDeque::new(),
            pending_preedit_cursor_updates: VecDeque::new(),
            preedit_cursor_range: None,
            chrome_specs: BTreeMap::new(),
            #[cfg(feature = "linux-atspi")]
            atspi_bridge: None,
            #[cfg(feature = "linux-atspi")]
            atspi_tree: crate::linux::atspi_dbus::AtSpiTreeState::new(
                crate::linux::atspi_dbus::DEFAULT_ATSPI_APP_NAME,
            ),
            appearance: crate::linux::LinuxAppearanceState::new(),
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            appearance_listener: None,
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            tray_items: BTreeMap::new(),
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            pending_tray_events: VecDeque::new(),
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            hotkey_items: BTreeMap::new(),
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            sni_watcher_available: false,
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            global_shortcuts_available: false,
            pending_tray_removals: Arc::new(Mutex::new(Vec::new())),
            pending_hotkey_removals: Arc::new(Mutex::new(Vec::new())),
            pending_hotkey_triggers: VecDeque::new(),
            pending_shell_events: VecDeque::new(),
            next_shell_id: 1,
        }
    }

    /// 尝试按环境变量（`WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR`）连接真实 Wayland compositor。
    ///
    /// # Errors
    /// 未检测到 `WAYLAND_DISPLAY`、socket 不可达、缺少必需全局协议或当前目标未启用
    /// `target_os = "linux" + linux-wayland` 时返回 [`FormaError::CapabilityDenied`]。
    pub fn connect_display() -> Result<Self, FormaError> {
        let display = std::env::var("WAYLAND_DISPLAY").ok();
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok();
        Self::connect_display_with(display.as_deref(), runtime_dir.as_deref())
    }

    /// 使用显式 `display` 与 `runtime_dir` 连接真实 Wayland compositor（便于无全局状态单测）。
    ///
    /// # Errors
    /// 参数为空、相对路径缺少 `runtime_dir`、socket 不可达、缺少 `wl_compositor` / `wl_shm` /
    /// `xdg_wm_base` 或未启用 `target_os = "linux" + linux-wayland` 时返回
    /// [`FormaError::CapabilityDenied`]。
    pub fn connect_display_with(
        display: Option<&str>,
        runtime_dir: Option<&str>,
    ) -> Result<Self, FormaError> {
        let (display_name, socket_path) = resolve_wayland_socket_path(display, runtime_dir)?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let _ = display_name;
            let (wire, proto) = wire::WaylandClient::connect_and_bind(&socket_path)?;
            let mut surface = Self::new();
            surface.protocol = proto;
            surface.wire = Some(wire);
            surface.sync_vsync_from_wire();
            surface.init_appearance_portal();
            Ok(surface)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!(
                    "Wayland client transport requires target_os=linux and feature linux-wayland (display='{display_name}', socket='{}')",
                    socket_path.display()
                ),
            ))
        }
    }

    /// Opens `org.freedesktop.appearance` settings read and `SettingChanged` listener within one shared budget.
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    fn init_appearance_portal(&mut self) {
        #[cfg(all(not(target_env = "ohos"), feature = "linux-portal"))]
        {
            if !crate::linux::portal::is_session_bus_reachable() {
                return;
            }
            let deadline = crate::linux::portal::appearance_deadline();
            let Ok((scheme, contrast, reduced)) =
                crate::linux::portal::read_appearance_with_reduced_motion_until(deadline)
            else {
                return;
            };
            self.appearance.record_snapshot((scheme, contrast));
            if let Some(reduced) = reduced {
                self.appearance.record_reduced_motion(reduced);
            }
            if let Ok(listener) =
                crate::linux::portal::PortalAppearanceListener::connect_from_env_until(deadline)
            {
                self.appearance_listener = Some(listener);
            }
            self.sni_watcher_available =
                crate::linux::tray::StatusNotifierClient::probe_watcher_available();
            self.global_shortcuts_available =
                crate::linux::portal::probe_global_shortcuts_available();
        }
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    fn pump_appearance_events(&mut self) {
        let Some(listener) = self.appearance_listener.as_mut() else {
            return;
        };
        for msg in listener.poll_messages() {
            if let Some(ev) = crate::linux::portal::parse_setting_changed_signal(&msg) {
                self.appearance.record_portal_event(ev);
            }
        }
        if !listener.is_connected() {
            self.appearance_listener = None;
        }
    }

    /// Reads `org.freedesktop.appearance` from XDG Desktop Portal and caches any updates.
    pub fn sync_appearance_settings(
        &mut self,
    ) -> (
        Option<forma_kernel::ColorScheme>,
        Option<forma_kernel::ContrastMode>,
    ) {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if crate::linux::portal::is_session_bus_reachable()
                && let Ok((scheme, contrast, reduced)) =
                    crate::linux::portal::read_appearance_with_reduced_motion_until(
                        crate::linux::portal::appearance_deadline(),
                    )
            {
                self.appearance.record_snapshot((scheme, contrast));
                if let Some(reduced) = reduced {
                    self.appearance.record_reduced_motion(reduced);
                }
            }
        }
        self.appearance.current()
    }

    /// Returns the latest cached `(color_scheme, contrast)` from `org.freedesktop.appearance`.
    #[must_use]
    pub fn current_appearance(
        &self,
    ) -> (
        Option<forma_kernel::ColorScheme>,
        Option<forma_kernel::ContrastMode>,
    ) {
        self.appearance.current()
    }

    /// Returns the latest cached `reduced-motion` from `org.freedesktop.appearance` (`None` if absent).
    #[must_use]
    pub fn reduced_motion(&self) -> Option<bool> {
        self.appearance.reduced_motion()
    }

    /// Drains deduplicated Linux appearance preference events queued since the last call.
    #[must_use]
    pub fn take_appearance_events(&mut self) -> Vec<crate::linux::LinuxAppearanceEvent> {
        self.appearance.take_events()
    }

    #[cfg(all(
        test,
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    pub(crate) fn connect_appearance_listener_with(
        &mut self,
        addr: &str,
    ) -> Result<(), FormaError> {
        self.appearance_listener =
            Some(crate::linux::portal::PortalAppearanceListener::connect_address(addr)?);
        Ok(())
    }

    /// 是否已连接到真实 Wayland compositor 并完成核心全局协议绑定。
    #[must_use]
    pub fn is_compositor_connected(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            self.wire.is_some()
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            false
        }
    }

    /// 已成功通过真实 Wayland wire (`wl_shm` + `wl_surface.commit`) 提交的帧数。
    #[must_use]
    pub fn wire_frames_committed(&self) -> u64 {
        self.wire_frames_committed
    }

    /// 累计向 `wl_shm` 写入的像素字节数（`SceneDirect` 直通路径保持为 `0`）。
    #[must_use]
    pub const fn shm_bytes_written(&self) -> u64 {
        self.shm_bytes_written
    }

    /// 在已配置的父窗口上打开 `xdg_popup`（菜单、下拉框或嵌套弹窗）。
    ///
    /// # Errors
    /// 未连接合成器返回 [`FormaError::CapabilityDenied`]；父窗口未打开/未配置或参数非法返回
    /// [`FormaError::InvalidOperation`]。
    pub fn open_popup(
        &mut self,
        parent: WindowId,
        spec: &WaylandPopupSpec,
    ) -> Result<WindowId, FormaError> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            if self.wire.is_none() {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            }
            let parent_scale = self
                .core
                .get(parent)
                .filter(|w| w.open)
                .map(|w| w.scale_factor)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("Wayland popup parent window {parent:?} not open"),
                })?;
            let parent_scale_state = self
                .wire
                .as_ref()
                .map(|w| w.scale_state_for_window(parent))
                .unwrap_or_default();
            let (phys_w, phys_h) = state::resolve_window_physical_size(
                parent_scale_state,
                spec.width,
                spec.height,
                parent_scale,
            );
            let mut win_spec = WindowSpec::new("", spec.width, spec.height);
            win_spec.scale_factor = parent_scale;
            let placeholder = WaylandShmBuffer::default();
            let wire = self.wire.as_mut();
            let id = self
                .core
                .insert_window_with(placeholder, &win_spec, false, |win_id| {
                    let Some(wire) = wire else {
                        return Err(forma_runtime::capability_denied(
                            "shell.linux.wayland",
                            "WaylandWindowSurface is not connected to a compositor",
                        ));
                    };
                    let shm = WaylandShmBuffer::new(phys_w, phys_h)?;
                    wire.create_popup(win_id, parent, spec, parent_scale)?;
                    Ok(shm)
                })?;
            self.frame_pacers.insert(id.0, WaylandFramePacer::default());
            Ok(id)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = (parent, spec);
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
    }

    /// 触发客户端自绘装饰（CSD）顶层窗口的交互式拖拽移动。
    ///
    /// # Errors
    /// 未连接合成器或缺少 `wl_seat` 返回 [`FormaError::CapabilityDenied`]；窗口非打开顶层或缺少有效按压 serial 返回
    /// [`FormaError::InvalidOperation`]。
    pub fn begin_interactive_move(&mut self, id: WindowId) -> Result<(), FormaError> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let Some(wire) = self.wire.as_mut() else {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            };
            if !self.core.is_open(id) {
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland window {id:?} not open"),
                });
            }
            let chrome = self.chrome_specs.get(&id.0);
            wire.begin_interactive_move(id, chrome)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = id;
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
    }

    /// 触发客户端自绘装饰（CSD）顶层窗口的交互式边缘拖拽缩放。
    ///
    /// # Errors
    /// `edge == WaylandResizeEdge::None`、窗口非打开顶层或缺少有效按压 serial 返回 [`FormaError::InvalidOperation`]；
    /// 未连接合成器或缺少 `wl_seat` 返回 [`FormaError::CapabilityDenied`]。
    pub fn begin_interactive_resize(
        &mut self,
        id: WindowId,
        edge: WaylandResizeEdge,
    ) -> Result<(), FormaError> {
        if edge == WaylandResizeEdge::None {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland interactive resize edge must not be None".to_owned(),
            });
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let Some(wire) = self.wire.as_mut() else {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            };
            if !self.core.is_open(id) {
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland window {id:?} not open"),
                });
            }
            wire.begin_interactive_resize(id, edge)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = id;
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
    }

    /// 当前协议绑定状态快照。
    #[must_use]
    pub const fn protocol_state(&self) -> WaylandProtocolState {
        self.protocol
    }

    /// 排空累积的原生指针/滚轮/按键事件（供 `tick_with_inputs` 消费）。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        self.pump_wire_events();
        self.core.drain_native()
    }

    fn now_ns(&self) -> u64 {
        u64::try_from(self.clock_origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    /// 检查 `wl_surface.frame` 节拍是否允许提交下一帧（遮挡/最小化超时后自动放行防死锁）。
    #[must_use]
    pub fn is_frame_pacing_ready(&self) -> bool {
        let now_ns = self.now_ns();
        self.frame_pacers
            .values()
            .all(|pacer| pacer.is_ready(now_ns))
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    fn disconnect_wire(&mut self) {
        // Clear GPU backends strictly before dropping `wire` (`wl_surface` / `Connection`).
        #[cfg(feature = "gpu")]
        self.gpu_backends.clear();
        self.wire = None;
        self.protocol = WaylandProtocolState::default();
        self.frame_pacers.clear();
    }

    #[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
    fn record_frame_done(
        frame_pacers: &mut BTreeMap<u64, WaylandFramePacer>,
        win_id: WindowId,
        callback_ms: u32,
    ) {
        // Ignore late frame callbacks for windows that have already been closed.
        if let Some(pacer) = frame_pacers.get_mut(&win_id.0) {
            pacer.on_frame_done(callback_ms);
        }
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    fn sync_vsync_from_wire(&mut self) {
        if let Some(wire) = self.wire.as_ref() {
            let hz = wire
                .state
                .output_tracker
                .effective_refresh_hz()
                .unwrap_or(60);
            self.vsync.set_refresh_hz(hz);
        }
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    fn pump_wire_events(&mut self) {
        let Some(wire) = self.wire.as_mut() else {
            return;
        };
        let dispatch_res = wire.dispatch_nonblocking();
        self.protocol.decoration_mode = wire.state.decoration_mode;
        let hz = wire
            .state
            .output_tracker
            .effective_refresh_hz()
            .unwrap_or(60);
        self.vsync.set_refresh_hz(hz);
        for (win_id, callback_ms) in wire.state.frame_done_events.drain(..) {
            Self::record_frame_done(&mut self.frame_pacers, win_id, callback_ms);
        }
        for ev in wire.state.shell_events.drain(..) {
            match ev {
                ShellEvent::Resized {
                    id,
                    width,
                    height,
                    scale_factor,
                } => {
                    if let Some(entry) = self.core.get_mut(id) {
                        entry.width = width;
                        entry.height = height;
                        entry.scale_factor = scale_factor;
                        let scale_state = wire
                            .state
                            .windows
                            .get(&id.0)
                            .map(|w| w.scale_state)
                            .unwrap_or_default();
                        let (phys_w, phys_h) = state::resolve_window_physical_size(
                            scale_state,
                            width,
                            height,
                            scale_factor,
                        );
                        let _ = entry.handle.resize(phys_w, phys_h);
                        self.protocol.logical_width = width;
                        self.protocol.logical_height = height;
                        self.protocol.scale_factor = scale_factor.round().max(1.0) as u32;
                    }
                }
                ShellEvent::ScaleChanged { id, scale_factor } => {
                    if let Some(entry) = self.core.get_mut(id) {
                        entry.scale_factor = scale_factor;
                        let scale_state = wire
                            .state
                            .windows
                            .get(&id.0)
                            .map(|w| w.scale_state)
                            .unwrap_or_default();
                        let (phys_w, phys_h) = state::resolve_window_physical_size(
                            scale_state,
                            entry.width,
                            entry.height,
                            scale_factor,
                        );
                        let _ = entry.handle.resize(phys_w, phys_h);
                        self.protocol.scale_factor = scale_factor.round().max(1.0) as u32;
                    }
                }
                _ => {}
            }
            self.core.push_event(ev);
        }
        for ev in wire.state.native_events.drain(..) {
            self.core.push_native(ev);
        }
        self.pending_ime_events
            .extend(wire.state.ime_events.drain(..));
        state::extend_bounded_ime(
            &mut self.pending_delete_surrounding,
            wire.state.delete_surrounding_events.drain(..),
        );
        for update in wire.state.preedit_cursor_updates.drain(..) {
            self.preedit_cursor_range = update.1;
            state::push_bounded_ime(&mut self.pending_preedit_cursor_updates, update);
        }
        wire.complete_pending_dnd_drop();
        if dispatch_res.is_err() {
            self.disconnect_wire();
        }
    }

    /// 更新 `zwp_text_input_v3` 预编辑文本（空串取消组合并保持 Undo 干净）。
    pub fn push_ime_preedit(&mut self, text: &str, cursor_utf16: u32) {
        let ev = self.ime.set_preedit(text, cursor_utf16);
        self.preedit_cursor_range = (!text.is_empty()).then_some((cursor_utf16, cursor_utf16));
        self.pending_ime_events.push(ev);
    }

    /// 提交 `zwp_text_input_v3` 最终文本。
    pub fn push_ime_commit(&mut self, text: &str) {
        let ev = self.ime.commit(text);
        self.preedit_cursor_range = None;
        self.pending_ime_events.push(ev);
    }

    /// 更新候选窗光标矩形（`zwp_text_input_v3.set_cursor_rectangle`）。
    pub fn update_ime_caret_rect(&mut self, rect: ImeCursorRect) {
        self.ime.set_cursor_rect(rect);
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            wire.set_ime_cursor_rect(rect);
        }
    }

    /// 排空 IME 事件队列。
    #[must_use]
    pub fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        self.pump_wire_events();
        core::mem::take(&mut self.pending_ime_events)
    }

    /// 排空 `zwp_text_input_v3::delete_surrounding_text` 事件队列（UTF-8 字节计数）。
    #[must_use]
    pub fn take_delete_surrounding_events(&mut self) -> Vec<(WindowId, WaylandDeleteSurrounding)> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        self.pump_wire_events();
        self.pending_delete_surrounding.drain(..).collect()
    }

    /// 当前预编辑光标区间（UTF-16 码元偏移 `[begin, end]`；`None` 表示隐藏或无活跃预编辑）。
    #[must_use]
    pub const fn preedit_cursor_range(&self) -> Option<(u32, u32)> {
        self.preedit_cursor_range
    }

    /// 排空预编辑光标区间更新队列。
    #[must_use]
    pub fn take_preedit_cursor_updates(&mut self) -> Vec<(WindowId, Option<(u32, u32)>)> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        self.pump_wire_events();
        self.pending_preedit_cursor_updates.drain(..).collect()
    }

    /// 注入键盘修饰键快照。
    pub fn set_modifiers(&mut self, modifiers: KeyModifiers) {
        self.seat.set_modifiers(modifiers);
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            wire.state.seat_state.set_modifiers(modifiers);
        }
    }

    /// 最近一次修饰键位掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.seat.modifiers()
    }

    /// 注入指针按键快照。
    pub fn set_pointer_button(&mut self, button: PointerButton) {
        self.seat.set_pointer_button(button);
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            wire.state.seat_state.set_pointer_button(button);
        }
    }

    /// 最近一次指针按键。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.seat.last_pointer_button()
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

    /// 从 Wayland `wl_data_device` 同步当前选区到缓存并返回文本（受授权开关保护）。
    pub fn sync_clipboard(&mut self) -> Option<String> {
        if !self.clipboard_authorized {
            return None;
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            self.clipboard = wire.read_clipboard();
            if wire.is_disconnected() {
                self.disconnect_wire();
            }
        }
        self.clipboard.clone()
    }

    /// 写入剪贴板文本（强制授权与 `<= 4 MiB` 上限校验）。
    ///
    /// # Errors
    /// 未授权或载荷超限时返回 [`FormaError`]。
    pub fn write_clipboard(&mut self, text: &str) -> Result<(), FormaError> {
        crate::guard_clipboard_write(self.clipboard_authorized, text)?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            wire.write_clipboard(text)?;
        }
        self.clipboard = Some(text.to_owned());
        Ok(())
    }

    /// 读取 Wayland `wl_data_device` 富剪贴板载荷（断连或无 `wire` 时诚实返回 `CapabilityDenied`）。
    ///
    /// # Errors
    /// 未授权或无活跃 Wayland 连接时返回 [`FormaError::CapabilityDenied`]。
    pub fn read_clipboard_payload(&mut self) -> Result<Option<ClipboardPayload>, FormaError> {
        if !self.clipboard_authorized {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "clipboard read denied for unauthorized context",
            ));
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            let res = wire.read_clipboard_payload();
            if wire.is_disconnected() {
                self.disconnect_wire();
            }
            return res;
        }
        Err(forma_runtime::capability_denied(
            "clipboard",
            "Wayland wl_data_device unavailable (disconnected)",
        ))
    }

    /// 写入 Wayland `wl_data_device` 富剪贴板载荷（断连或无 `wire` 时诚实返回 `CapabilityDenied`，绝不伪造 `Ok`）。
    ///
    /// # Errors
    /// 未授权或无活跃 Wayland 连接时返回 [`FormaError::CapabilityDenied`]；
    /// 载荷非法或超限时返回 [`FormaError::InvalidOperation`]。
    pub fn write_clipboard_payload(
        &mut self,
        payload: &ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::guard_clipboard_payload_write(self.clipboard_authorized, payload)?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            let res = wire.write_clipboard_payload(payload);
            if wire.is_disconnected() {
                self.disconnect_wire();
            }
            return res;
        }
        Err(forma_runtime::capability_denied(
            "clipboard",
            "Wayland wl_data_device unavailable (disconnected)",
        ))
    }

    /// 排空指定窗口的 Wayland `wl_data_device` 跨应用拖放事件（按进入的 `wl_surface` 窗口 ID 隔离）。
    pub fn drain_drag_drop_events(&mut self, id: WindowId) -> Vec<DragDropEvent> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            return wire.state.dnd_state.drain_for_window(id);
        }
        let _ = id;
        Vec::new()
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
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if crate::linux::portal::is_session_bus_reachable() {
                return Ok(crate::linux::portal::open_file_chooser(req)?.unwrap_or_default());
            }
        }
        Err(forma_runtime::capability_denied(
            "file_dialog",
            "XDG desktop portal unavailable (requires linux-portal feature and session bus)",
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

    /// 连接默认环境变量指定的 AT-SPI2 D-Bus 总线（`AT_SPI_BUS_ADDRESS` 或 `DBUS_SESSION_BUS_ADDRESS`）。
    ///
    /// # Errors
    /// 未启用 `linux-atspi`、非 Unix 目标、环境变量缺失或 D-Bus 握手失败时返回 [`FormaError`]。
    pub fn connect_atspi(&mut self) -> Result<(), FormaError> {
        #[cfg(feature = "linux-atspi")]
        {
            let bridge = crate::linux::atspi_dbus::AtSpiDbusBridge::connect_from_env(
                crate::linux::atspi_dbus::AtSpiBridgeConfig::new(),
            )?;
            bridge.seed_elements_from(&self.atspi_tree);
            self.atspi_bridge = Some(bridge);
            Ok(())
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            Err(forma_runtime::capability_denied(
                "a11y.atspi_dbus",
                "AT-SPI2 bridge requires feature linux-atspi",
            ))
        }
    }

    /// 连接显式指定的 AT-SPI2 D-Bus 地址（如 `unix:path=/tmp/dbus-xxx`）。
    ///
    /// # Errors
    /// 未启用 `linux-atspi`、非 Unix 目标、地址不受支持或 D-Bus 握手失败时返回 [`FormaError`]。
    pub fn connect_atspi_with(&mut self, address: &str) -> Result<(), FormaError> {
        #[cfg(feature = "linux-atspi")]
        {
            let bridge = crate::linux::atspi_dbus::AtSpiDbusBridge::connect_address(
                address,
                crate::linux::atspi_dbus::AtSpiBridgeConfig::new(),
            )?;
            bridge.seed_elements_from(&self.atspi_tree);
            self.atspi_bridge = Some(bridge);
            Ok(())
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            let _ = address;
            Err(forma_runtime::capability_denied(
                "a11y.atspi_dbus",
                "AT-SPI2 bridge requires feature linux-atspi",
            ))
        }
    }

    /// AT-SPI2 D-Bus 桥接当前是否已连接且工作线程存活。
    #[must_use]
    pub fn is_atspi_connected(&self) -> bool {
        #[cfg(feature = "linux-atspi")]
        {
            self.atspi_bridge
                .as_ref()
                .is_some_and(crate::linux::atspi_dbus::AtSpiDbusBridge::is_connected)
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            false
        }
    }

    /// 解码并增量合并 AccessKit v3 语义树更新，供 AT-SPI2 D-Bus 导出。
    ///
    /// # Errors
    /// 未启用 `linux-atspi` 返回 [`FormaError::CapabilityDenied`]；载荷非法返回
    /// [`FormaError::InvalidOperation`]。
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        #[cfg(feature = "linux-atspi")]
        {
            self.atspi_tree.apply_accesskit(bytes)?;
            if let Some(bridge) = self.atspi_bridge.as_ref() {
                bridge.apply_accesskit(bytes)?;
            }
            Ok(())
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            let _ = bytes;
            Err(forma_runtime::capability_denied(
                "a11y.atspi_dbus",
                "AT-SPI2 bridge requires feature linux-atspi",
            ))
        }
    }

    /// 排空已确认有效的 AT-SPI2 反向语义动作。
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        #[cfg(feature = "linux-atspi")]
        if let Some(bridge) = self.atspi_bridge.as_ref() {
            self.pending_ax_actions
                .extend(bridge.take_semantic_actions());
        }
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
        let entry = self.core.get_mut(id).filter(|w| w.open).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Wayland window {id:?} not open"),
            }
        })?;
        let phys_w = width.max(1).saturating_mul(scale);
        let phys_h = height.max(1).saturating_mul(scale);
        entry.handle.resize(phys_w, phys_h)?;
        entry.width = width.max(1);
        entry.height = height.max(1);
        entry.scale_factor = scale as f32;
        let (resized_w, resized_h, resized_scale) = (entry.width, entry.height, entry.scale_factor);
        if self.is_compositor_connected() {
            self.protocol.logical_width = resized_w;
            self.protocol.logical_height = resized_h;
            self.protocol.scale_factor = scale;
        } else {
            self.protocol = WaylandProtocolState::desktop_defaults(width, height, scale);
        }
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
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            if self.wire.is_none() {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            }
            let (phys_w, phys_h) =
                state::physical_dims_from_scale(spec.width, spec.height, spec.scale_factor);
            let scale = spec.scale_factor.round().max(1.0) as u32;
            let placeholder = WaylandShmBuffer::default();
            let mut decoration_mode = self.protocol.decoration_mode;
            let wire = self.wire.as_mut();
            let id = self
                .core
                .insert_window_with(placeholder, spec, true, |win_id| {
                    let Some(wire) = wire else {
                        return Err(forma_runtime::capability_denied(
                            "shell.linux.wayland",
                            "WaylandWindowSurface is not connected to a compositor",
                        ));
                    };
                    wire.create_toplevel(
                        win_id,
                        &spec.title,
                        spec.width,
                        spec.height,
                        spec.scale_factor,
                        true,
                    )?;
                    decoration_mode = wire.state.decoration_mode;
                    WaylandShmBuffer::new(phys_w, phys_h)
                })?;
            self.protocol.logical_width = spec.width.max(1);
            self.protocol.logical_height = spec.height.max(1);
            self.protocol.scale_factor = scale;
            self.protocol.decoration_mode = decoration_mode;
            self.frame_pacers.insert(id.0, WaylandFramePacer::default());
            Ok(id)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = spec;
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        self.pump_wire_events();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        self.pump_appearance_events();
        self.drain_shell_removals();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        self.pump_tray_and_hotkey_events();
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        match self.core.get(id) {
            None => {
                return Err(FormaError::InvalidOperation {
                    reason: "Wayland 窗口句柄未知".to_owned(),
                });
            }
            Some(w) if !w.open => return Ok(()),
            Some(_) => {}
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        let teardown = self
            .wire
            .as_ref()
            .map_or_else(|| vec![id], |w| w.popup_teardown_order(id));
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        let teardown = vec![id];
        for &sub_id in &teardown {
            #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
            self.gpu_backends.remove(&sub_id.0);
            self.frame_pacers.remove(&sub_id.0);
            self.chrome_specs.remove(&sub_id.0);
            let _ = self.core.close_window_checked(sub_id, "Wayland");
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            for &sub_id in &teardown {
                wire.state.dnd_state.remove_window(sub_id);
                wire.destroy_window(sub_id);
            }
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "Wayland")?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_ref() {
            wire.set_title(id, title);
        }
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
        let portal_caps = crate::linux::portal_shell_caps();
        if self.is_compositor_connected() {
            let mut caps = PlatformCapabilities::PRESENT_PIXELS
                | PlatformCapabilities::MULTI_WINDOW
                | PlatformCapabilities::WINDOW_CHROME
                | PlatformCapabilities::NATIVE_POPUP
                | portal_caps;
            if self.protocol.text_input_v3 && self.protocol.seat {
                caps |= PlatformCapabilities::IME;
            }
            if self.protocol.data_device_manager && self.protocol.seat {
                caps |= PlatformCapabilities::CLIPBOARD;
            }
            if self.is_atspi_connected() {
                caps |= PlatformCapabilities::ACCESSIBILITY;
            }
            if self.protocol.cursor_shape {
                caps |= PlatformCapabilities::CURSOR;
            }
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            {
                if self.sni_watcher_available {
                    caps |= PlatformCapabilities::SYSTEM_TRAY;
                }
                if self.global_shortcuts_available {
                    caps |= PlatformCapabilities::GLOBAL_HOTKEY;
                }
            }
            caps
        } else {
            PlatformCapabilities::NONE
        }
    }

    fn set_cursor(
        &mut self,
        id: WindowId,
        cursor: forma_kernel::CursorIcon,
    ) -> Result<(), FormaError> {
        if !self.core.is_open(id) {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland window is not open".to_owned(),
            });
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let Some(wire) = self.wire.as_mut() else {
                return Err(forma_runtime::capability_denied(
                    "cursor",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            };
            wire.set_cursor(cursor)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = cursor;
            Err(forma_runtime::capability_denied(
                "cursor",
                "Wayland cursor requires linux-wayland feature on Linux",
            ))
        }
    }
}

fn resolve_frameless_chrome_spec(
    existing_chrome: Option<&forma_kernel::WindowChromeSpec>,
    core_title: Option<&str>,
    frameless: bool,
) -> forma_kernel::WindowChromeSpec {
    let mut spec = match existing_chrome {
        Some(existing) => existing.clone(),
        None => {
            let mut default_spec = forma_kernel::WindowChromeSpec::default();
            if let Some(title) = core_title {
                default_spec.title = title.to_owned();
            }
            default_spec
        }
    };
    spec.decorations = !frameless;
    spec
}

impl WaylandWindowSurface {
    /// Return the current effective Wayland decoration mode (`SPEC-V4-05-R1`).
    #[must_use]
    pub const fn decoration_mode(&self) -> WaylandDecorationMode {
        self.protocol.decoration_mode
    }

    /// Toggle server-side vs client-side (frameless) decorations preserving existing chrome fields
    /// and the live window title when no prior `WindowChromeSpec` was applied.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when not connected to a compositor.
    pub fn set_frameless(&mut self, id: WindowId, frameless: bool) -> Result<(), FormaError> {
        let existing_chrome = self.chrome_specs.get(&id.0).map(|(s, _)| s);
        let core_title = self.core.get(id).map(|w| w.title.as_str());
        let spec = resolve_frameless_chrome_spec(existing_chrome, core_title, frameless);
        crate::shell::OsShell::apply_window_chrome(self, id, &spec)
    }
}

impl crate::shell::OsShell for WaylandWindowSurface {
    fn apply_window_chrome(
        &mut self,
        window: WindowId,
        spec: &forma_kernel::WindowChromeSpec,
    ) -> Result<(), FormaError> {
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "window_chrome",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        self.set_title(window, &spec.title)?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            wire.set_window_decorations(window, spec.decorations)?;
            self.protocol.decoration_mode = wire.state.decoration_mode;
        }
        let entry = self
            .chrome_specs
            .entry(window.0)
            .or_insert_with(|| (spec.clone(), Vec::new()));
        entry.0 = spec.clone();
        Ok(())
    }

    fn set_chrome_interactive_rects(
        &mut self,
        window: WindowId,
        rects: &[Rect],
    ) -> Result<(), FormaError> {
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "window_chrome",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        if !self.core.is_open(window) {
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland window {window:?} not open"),
            });
        }
        let entry = self
            .chrome_specs
            .entry(window.0)
            .or_insert_with(|| (forma_kernel::WindowChromeSpec::default(), Vec::new()));
        entry.1 = rects.to_vec();
        Ok(())
    }

    fn open_popup(
        &mut self,
        parent: WindowId,
        spec: &crate::shell::NativePopupSpec,
    ) -> Result<crate::shell::NativePopupHandle, FormaError> {
        let wl_spec = WaylandPopupSpec {
            anchor_rect: spec.anchor,
            width: spec.width,
            height: spec.height,
            anchor: WaylandPopupAnchor::BottomLeft,
            gravity: WaylandPopupGravity::BottomRight,
            offset_x: 0,
            offset_y: 0,
            constraint_adjustment: 0,
            grab: spec.grab,
        };
        let window = Self::open_popup(self, parent, &wl_spec)?;
        Ok(crate::shell::NativePopupHandle { window, parent })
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
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "file_dialog",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if crate::linux::portal::is_session_bus_reachable() {
                return crate::linux::portal::save_file_chooser(spec);
            }
        }
        Err(forma_runtime::capability_denied(
            "file_dialog",
            "XDG desktop portal unavailable (requires linux-portal feature and session bus)",
        ))
    }

    fn send_notification(
        &mut self,
        spec: &crate::shell::NotificationSpec,
    ) -> Result<(), FormaError> {
        spec.validate()?;
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "notifications",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if crate::linux::portal::is_session_bus_reachable() {
                return crate::linux::portal::add_notification(spec);
            }
        }
        Err(forma_runtime::capability_denied(
            "notifications",
            "XDG desktop portal unavailable (requires linux-portal feature and session bus)",
        ))
    }

    fn create_tray(
        &mut self,
        spec: &crate::shell::TraySpec,
    ) -> Result<crate::shell::TrayHandle, FormaError> {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if !self.is_compositor_connected() {
                return Err(forma_runtime::capability_denied(
                    "system_tray",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            }
            let client = crate::linux::tray::StatusNotifierClient::connect_env(spec, Vec::new())?;
            let id = self.next_shell_id;
            self.next_shell_id = self.next_shell_id.saturating_add(1);
            self.tray_items.insert(id, client);
            self.sni_watcher_available = true;
            return Ok(crate::shell::TrayHandle::new(
                id,
                Some(Arc::clone(&self.pending_tray_removals)),
            ));
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = spec;
            Err(forma_runtime::capability_denied(
                "system_tray",
                "Linux StatusNotifierItem requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    fn remove_tray(&mut self, mut handle: crate::shell::TrayHandle) -> Result<(), FormaError> {
        let id = handle.id();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            let removed = self.tray_items.remove(&id).is_some();
            if !removed && !self.sni_watcher_available {
                return Err(forma_runtime::capability_denied(
                    "system_tray",
                    "StatusNotifierWatcher unavailable",
                ));
            }
            handle.mark_removed();
            return Ok(());
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = (&mut handle, id);
            Err(forma_runtime::capability_denied(
                "system_tray",
                "Linux StatusNotifierItem requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    fn register_global_hotkey(
        &mut self,
        spec: &crate::shell::GlobalHotkeySpec,
    ) -> Result<crate::shell::GlobalHotkeyHandle, FormaError> {
        spec.validate()?;
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if !self.is_compositor_connected() {
                return Err(forma_runtime::capability_denied(
                    "global_hotkey",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            }
            let id = self.next_shell_id;
            let shortcut_id = format!("forma-hk-{id}");
            let handle = crate::linux::portal::PortalGlobalShortcutHandle::register_env(
                shortcut_id,
                &spec.shortcut,
            )?;
            self.next_shell_id = self.next_shell_id.saturating_add(1);
            self.hotkey_items.insert(id, handle);
            self.global_shortcuts_available = true;
            return Ok(crate::shell::GlobalHotkeyHandle::new(
                id,
                spec.shortcut.clone(),
                Some(Arc::clone(&self.pending_hotkey_removals)),
            ));
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            Err(forma_runtime::capability_denied(
                "global_hotkey",
                "Wayland GlobalShortcuts requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    fn unregister_global_hotkey(
        &mut self,
        mut handle: crate::shell::GlobalHotkeyHandle,
    ) -> Result<(), FormaError> {
        let id = handle.id();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            let removed = self.hotkey_items.remove(&id).is_some();
            if !removed && !self.global_shortcuts_available {
                return Err(forma_runtime::capability_denied(
                    "global_hotkey",
                    "GlobalShortcuts portal unavailable",
                ));
            }
            handle.mark_removed();
            return Ok(());
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = (&mut handle, id);
            Err(forma_runtime::capability_denied(
                "global_hotkey",
                "Wayland GlobalShortcuts requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    fn start_drag(
        &mut self,
        window: WindowId,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            return wire.start_drag(window, payload);
        }
        let _ = window;
        Err(forma_runtime::capability_denied(
            "drag_drop",
            "Wayland outbound drag requires target_os=linux and feature linux-wayland",
        ))
    }

    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        crate::linux::query_linux_permission("Wayland", kind)
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        self.query_permission(kind)
    }

    /// Forwarded from desktop URI handler / argv activation.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        self.pending_shell_events.drain(..).collect()
    }
}

impl WaylandWindowSurface {
    fn drain_shell_removals(&mut self) {
        let tray_ids: Vec<u64> = self
            .pending_tray_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        let hk_ids: Vec<u64> = self
            .pending_hotkey_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            for id in tray_ids {
                self.tray_items.remove(&id);
            }
            for id in hk_ids {
                self.hotkey_items.remove(&id);
            }
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = (tray_ids, hk_ids);
        }
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    fn pump_tray_and_hotkey_events(&mut self) {
        for (&tray_id, client) in &self.tray_items {
            for ev in client.take_events() {
                if let Some(shell_ev) = crate::linux::tray_event_to_shell_event(tray_id, &ev) {
                    crate::shell::push_shell_event_bounded(
                        &mut self.pending_shell_events,
                        shell_ev,
                    );
                }
                if self.pending_tray_events.len() >= crate::linux::tray::MAX_TRAY_EVENTS {
                    let _ = self.pending_tray_events.pop_front();
                }
                self.pending_tray_events.push_back(ev);
            }
        }
        for (&id, hk) in &mut self.hotkey_items {
            let hits = hk.poll_activated();
            for _ in 0..hits {
                crate::shell::push_shell_event_bounded(
                    &mut self.pending_shell_events,
                    crate::shell::ShellEvent::GlobalHotkeyTriggered { hotkey_id: id },
                );
                if self.pending_hotkey_triggers.len() >= crate::linux::MAX_APPEARANCE_EVENT_QUEUE {
                    let _ = self.pending_hotkey_triggers.pop_front();
                }
                self.pending_hotkey_triggers.push_back(id);
            }
        }
    }

    /// Update exported `com.canonical.dbusmenu` items for an active tray item.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `linux-portal` is disabled, or
    /// [`FormaError::InvalidOperation`] if `handle_id` is unknown.
    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    pub fn set_tray_menu(
        &mut self,
        handle_id: u64,
        items: Vec<crate::linux::tray::LinuxTrayMenuItem>,
    ) -> Result<(), FormaError> {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            let client =
                self.tray_items
                    .get(&handle_id)
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: format!("unknown Wayland tray handle {handle_id}"),
                    })?;
            return client.set_menu(items);
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = (handle_id, items);
            Err(forma_runtime::capability_denied(
                "system_tray",
                "Linux StatusNotifierItem requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    /// Take queued `StatusNotifierItem` / `dbusmenu` events drained since the last call.
    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    pub fn take_tray_events(&mut self) -> Vec<crate::linux::tray::LinuxTrayEvent> {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            return self.pending_tray_events.drain(..).collect();
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        Vec::new()
    }

    /// Take queued global hotkey trigger IDs drained since the last poll (bounded FIFO).
    pub fn take_hotkey_triggers(&mut self) -> Vec<u64> {
        self.pending_hotkey_triggers.drain(..).collect()
    }
}

impl PresentTarget for WaylandWindowSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
    }

    fn supports_scene_direct(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
        {
            self.is_compositor_connected()
                && crate::common::scene_direct_supported(true, self.gpu_fallback_cpu)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland", feature = "gpu")))]
        {
            false
        }
    }

    fn register_font_bytes(
        &mut self,
        font_id: u64,
        bytes: std::sync::Arc<[u8]>,
    ) -> Result<(), FormaError> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
        {
            if font_id == 0 {
                return Err(FormaError::InvalidOperation {
                    reason: "font_id must be non-zero".to_owned(),
                });
            }
            if bytes.is_empty() {
                return Err(FormaError::InvalidOperation {
                    reason: "font bytes must not be empty".to_owned(),
                });
            }
            for (backend, _) in self.gpu_backends.values_mut() {
                backend.register_font_bytes(font_id, Arc::clone(&bytes))?;
            }
            self.registered_fonts.insert(font_id, bytes);
            Ok(())
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland", feature = "gpu")))]
        {
            let _ = (font_id, bytes);
            Ok(())
        }
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect {
                scene,
                damage,
                viewport,
                scale_factor,
            } => {
                #[cfg(all(target_os = "linux", feature = "linux-wayland", feature = "gpu"))]
                {
                    if self.gpu_fallback_cpu {
                        return Err(forma_runtime::capability_denied(
                            "platform.linux.wayland",
                            "WaylandWindowSurface fell back to wl_shm after GPU failures",
                        ));
                    }
                    let entry = self.core.get(window).filter(|w| w.open).ok_or_else(|| {
                        FormaError::InvalidOperation {
                            reason: format!("Wayland window {window:?} not open"),
                        }
                    })?;
                    let lw = if viewport.width.is_finite() && viewport.width > 0.0 {
                        viewport.width.round().clamp(1.0, u32::MAX as f32) as u32
                    } else {
                        entry.width.max(1)
                    };
                    let lh = if viewport.height.is_finite() && viewport.height > 0.0 {
                        viewport.height.round().clamp(1.0, u32::MAX as f32) as u32
                    } else {
                        entry.height.max(1)
                    };
                    let has_explicit_scale_override = scale_factor.is_finite()
                        && scale_factor > 0.0
                        && (scale_factor - entry.scale_factor).abs() > f32::EPSILON;
                    let eff_scale = if scale_factor.is_finite() && scale_factor > 0.0 {
                        scale_factor
                    } else {
                        entry.scale_factor
                    };
                    let scale_state = if has_explicit_scale_override {
                        state::WaylandScaleState::default()
                    } else {
                        self.wire
                            .as_ref()
                            .map(|w| w.scale_state_for_window(window))
                            .unwrap_or_default()
                    };
                    let (phys_w_u32, phys_h_u32) =
                        state::resolve_window_physical_size(scale_state, lw, lh, eff_scale);
                    let pw = phys_w_u32.min(u32::from(u16::MAX)) as u16;
                    let ph = phys_h_u32.min(u32::from(u16::MAX)) as u16;
                    if pw == 0 || ph == 0 {
                        return Err(forma_runtime::capability_denied(
                            "platform.linux.wayland",
                            "Wayland SceneDirect surface dimensions must be non-zero",
                        ));
                    }
                    let (prep_res, prep_disconnected) = if let Some(wire) = self.wire.as_mut() {
                        let res = wire.prepare_scene_direct_commit(
                            window,
                            lw,
                            lh,
                            u32::from(pw),
                            u32::from(ph),
                        );
                        (res, wire.is_disconnected())
                    } else {
                        return Err(forma_runtime::capability_denied(
                            "shell.linux.wayland",
                            "WaylandWindowSurface is not connected to a compositor",
                        ));
                    };
                    if prep_disconnected {
                        self.disconnect_wire();
                    }
                    prep_res?;
                    if !self.gpu_backends.contains_key(&window.0) {
                        let attach_res = if let Some(wire) = self.wire.as_ref() {
                            wire.attach_gpu_window(window, pw, ph)
                        } else {
                            return Err(forma_runtime::capability_denied(
                                "shell.linux.wayland",
                                "WaylandWindowSurface is not connected to a compositor",
                            ));
                        };
                        let mut backend = match attach_res {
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
                        // Do not penalize `consecutive_gpu_failures` on font registration failure.
                        replay_registered_fonts(&mut self.registered_fonts, |font_id, bytes| {
                            backend.register_font_bytes(font_id, bytes)
                        })?;
                        self.gpu_backends.insert(window.0, (backend, (pw, ph)));
                    }
                    let (outcome, exhausted) = if let Some((backend, stored_dims)) =
                        self.gpu_backends.get_mut(&window.0)
                    {
                        if *stored_dims != (pw, ph) {
                            backend.resize(pw, ph);
                            *stored_dims = (pw, ph);
                        }
                        let skipped_before = backend.skipped_present_count();
                        let res = if damage.is_empty() {
                            backend.present_frame(&scene).map(|_| ())
                        } else {
                            backend.present_frame_damaged(&scene, &damage).map(|_| ())
                        };
                        let exhausted = backend.device_recovery_state()
                            == forma_render::DeviceRecoveryState::FailedFallbackCpu;
                        (
                            res.map(|()| {
                                scene_direct_present_outcome(
                                    skipped_before,
                                    backend.skipped_present_count(),
                                    damage.len(),
                                )
                            }),
                            exhausted,
                        )
                    } else {
                        return Err(forma_runtime::capability_denied(
                            "render-gpu-window",
                            "GPU backend unavailable",
                        ));
                    };
                    if outcome.is_err() {
                        self.gpu_backends.remove(&window.0);
                        crate::common::record_gpu_surface_failure(
                            &mut self.consecutive_gpu_failures,
                            &mut self.gpu_fallback_cpu,
                            exhausted,
                        );
                    } else {
                        self.consecutive_gpu_failures = 0;
                    }
                    return outcome;
                }
                #[cfg(not(all(target_os = "linux", feature = "linux-wayland", feature = "gpu")))]
                {
                    let _ = (scene, damage, viewport, scale_factor);
                    return Err(forma_runtime::capability_denied(
                        "platform.linux.wayland",
                        "WaylandWindowSurface falls back to wl_shm when GPU compositor is unavailable",
                    ));
                }
            }
        };
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let (stride, expected) = checked_packed_rgba_frame(
                "Wayland",
                pixels.width,
                pixels.height,
                pixels.rgba.len(),
            )?;
            if !self.core.is_open(window) {
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland window {window:?} not open"),
                });
            }
            let (wire_result, disconnected) = if let Some(wire) = self.wire.as_mut() {
                let res = wire.commit_shm_frame(
                    window,
                    &pixels.rgba[..expected],
                    pixels.width,
                    pixels.height,
                    stride,
                    &damage,
                );
                (res, wire.is_disconnected())
            } else {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            };
            if disconnected {
                self.disconnect_wire();
            }
            let armed_frame_cb = matches!(wire_result, Ok(true));
            let entry = self
                .core
                .get_mut(window)
                .filter(|w| w.open)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("Wayland window {window:?} not open"),
                })?;
            let wire_ok = wire_result.is_ok();
            record_shm_commit_after_wire(
                &mut entry.handle,
                &pixels.rgba,
                pixels.width,
                pixels.height,
                &damage,
                wire_result.map(|_| ()),
            )?;
            if wire_ok {
                self.shm_bytes_written = self.shm_bytes_written.saturating_add(expected as u64);
            }
            if armed_frame_cb {
                let now_ns = self.now_ns();
                self.frame_pacers
                    .entry(window.0)
                    .or_default()
                    .on_frame_requested(now_ns);
            }
            self.wire_frames_committed = self.wire_frames_committed.saturating_add(1);
            if damage.is_empty() {
                Ok(PresentOutcome::PresentedFull)
            } else {
                Ok(PresentOutcome::PresentedPartial {
                    rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                })
            }
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = (window, &pixels, &damage);
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
    }
}

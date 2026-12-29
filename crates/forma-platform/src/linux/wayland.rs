//! 轻量 Linux Wayland 桌面后端与原生 Unix socket / `wl_shm` 传输（`SPEC-V3-02-R5`）。
//!
//! 职责边界：
//! - 全部核心协议状态、Wayland 小端线协议编解码、`wl_shm` 缓冲生命周期、脏区追踪、
//!   `zwp_text_input_v3` IME 桥接、有界剪贴板与 AT-SPI2 反向动作分派均为 100% 纯安全 Rust，
//!   可在所有宿主平台直接编译与单测；
//! - 原生 Unix domain socket (`SCM_RIGHTS`) 与 `memfd_create` 封装严格隔离在
//!   `crate::linux::ffi::wayland_ffi`（`ADR-008/018`）；
//! - 未配置 `WAYLAND_DISPLAY`、socket 不可达、缺少必需全局协议或未启用
//!   `target_os = "linux" + linux-wayland` 时，[`WaylandWindowSurface::connect_display`]
//!   显式返回 [`FormaError::CapabilityDenied`]，绝不伪造成功。

use std::path::{Component, Path, PathBuf};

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

// Standard Wayland core and stable xdg-shell object IDs / opcodes.
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
const WL_DISPLAY_ID: u32 = 1;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_DISPLAY_OP_SYNC: u16 = 0;
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
const WL_DISPLAY_OP_GET_REGISTRY: u16 = 1;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_DISPLAY_EV_ERROR: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_DISPLAY_EV_DELETE_ID: u16 = 1;

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
const WL_REGISTRY_OP_BIND: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_REGISTRY_EV_GLOBAL: u16 = 0;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_CALLBACK_EV_DONE: u16 = 0;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_COMPOSITOR_OP_CREATE_SURFACE: u16 = 0;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SHM_OP_CREATE_POOL: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SHM_FORMAT_ARGB8888: u32 = 0;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SHM_POOL_OP_CREATE_BUFFER: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SHM_POOL_OP_DESTROY: u16 = 1;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_BUFFER_OP_DESTROY: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_BUFFER_EV_RELEASE: u16 = 0;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SURFACE_OP_DESTROY: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SURFACE_OP_ATTACH: u16 = 1;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SURFACE_OP_DAMAGE: u16 = 2;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SURFACE_OP_COMMIT: u16 = 6;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const WL_SURFACE_OP_DAMAGE_BUFFER: u16 = 9;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_WM_BASE_OP_GET_XDG_SURFACE: u16 = 2;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_WM_BASE_OP_PONG: u16 = 3;
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
const XDG_WM_BASE_EV_PING: u16 = 0;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_SURFACE_OP_DESTROY: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_SURFACE_OP_GET_TOPLEVEL: u16 = 1;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_SURFACE_OP_ACK_CONFIGURE: u16 = 4;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_SURFACE_EV_CONFIGURE: u16 = 0;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_TOPLEVEL_OP_DESTROY: u16 = 0;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const XDG_TOPLEVEL_OP_SET_TITLE: u16 = 2;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const MAX_ROUNDTRIP_READS: usize = 256;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const MAX_CLIENT_OBJECT_ID: u32 = 0xFEFF_FFFF;
#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
const MAX_PENDING_BUFFERS: usize = 64;

/// 已解码的单条 Wayland 小端线协议事件帧。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaylandWireEvent {
    pub(crate) object_id: u32,
    pub(crate) opcode: u16,
    pub(crate) payload: Vec<u8>,
}

/// 编码一条 Wayland 请求帧（校验 `8 + payload.len()` 为 4 字节对齐且未超出 `u16`）。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(crate) fn encode_request(
    object_id: u32,
    opcode: u16,
    payload: &[u8],
) -> Result<Vec<u8>, FormaError> {
    let total = payload
        .len()
        .checked_add(8)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "Wayland request size overflow".to_owned(),
        })?;
    if !total.is_multiple_of(4) {
        return Err(FormaError::InvalidOperation {
            reason: format!("Wayland request size {total} is not 4-byte aligned"),
        });
    }
    let total_u16 = u16::try_from(total).map_err(|_| FormaError::InvalidOperation {
        reason: format!("Wayland request size {total} exceeds u16::MAX"),
    })?;
    let size_opcode = (u32::from(total_u16) << 16) | u32::from(opcode);
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&object_id.to_le_bytes());
    out.extend_from_slice(&size_opcode.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// 编码 Wayland 字符串（`u32` 含结尾 NUL 长度 + UTF-8 字节 + NUL + 4 字节零填充）。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(crate) fn encode_wl_string(s: &str, out: &mut Vec<u8>) -> Result<(), FormaError> {
    if s.as_bytes().contains(&0) {
        return Err(FormaError::InvalidOperation {
            reason: "Wayland string contains embedded NUL byte".to_owned(),
        });
    }
    let len_with_nul = s
        .len()
        .checked_add(1)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "Wayland string length overflow".to_owned(),
        })?;
    let len_u32 = u32::try_from(len_with_nul).map_err(|_| FormaError::InvalidOperation {
        reason: "Wayland string length exceeds u32::MAX".to_owned(),
    })?;
    let padded = len_with_nul.checked_add(3).map(|v| v & !3).ok_or_else(|| {
        FormaError::InvalidOperation {
            reason: "Wayland string padded length overflow".to_owned(),
        }
    })?;
    let pad_bytes = padded - len_with_nul;
    out.extend_from_slice(&len_u32.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    out.push(0);
    if pad_bytes > 0 {
        out.extend(core::iter::repeat_n(0u8, pad_bytes));
    }
    Ok(())
}

/// 从字节流解码全部完整的 Wayland 事件帧，返回 `(events, consumed_bytes)`。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(crate) fn decode_events(buf: &[u8]) -> Result<(Vec<WaylandWireEvent>, usize), FormaError> {
    let mut events = Vec::new();
    let mut offset = 0usize;
    while offset.saturating_add(8) <= buf.len() {
        let header = &buf[offset..offset + 8];
        let object_id = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let size_opcode = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let opcode = (size_opcode & 0xFFFF) as u16;
        let size = (size_opcode >> 16) as usize;
        if size < 8 || !size.is_multiple_of(4) {
            return Err(FormaError::InvalidOperation {
                reason: format!("Malformed Wayland event frame size={size} for object={object_id}"),
            });
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland event frame offset overflow".to_owned(),
            })?;
        if end > buf.len() {
            break;
        }
        events.push(WaylandWireEvent {
            object_id,
            opcode,
            payload: buf[offset + 8..end].to_vec(),
        });
        offset = end;
    }
    Ok((events, offset))
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
fn read_u32_le(payload: &[u8], offset: &mut usize) -> Result<u32, FormaError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "Wayland payload offset overflow".to_owned(),
        })?;
    let slice = payload
        .get(*offset..end)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "Wayland payload truncated while reading u32".to_owned(),
        })?;
    *offset = end;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
fn read_wl_string(payload: &[u8], offset: &mut usize) -> Result<String, FormaError> {
    let len = read_u32_le(payload, offset)? as usize;
    if len == 0 {
        return Ok(String::new());
    }
    let padded =
        len.checked_add(3)
            .map(|v| v & !3)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland string padded length overflow".to_owned(),
            })?;
    let end = offset
        .checked_add(padded)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "Wayland string payload offset overflow".to_owned(),
        })?;
    let raw = payload
        .get(*offset..end)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "Wayland payload truncated while reading string".to_owned(),
        })?;
    *offset = end;
    let str_end = len.saturating_sub(1);
    Ok(String::from_utf8_lossy(&raw[..str_end]).into_owned())
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
fn clip_damage_rect(rect: Rect, width: i32, height: i32) -> Option<(i32, i32, i32, i32)> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
    {
        return None;
    }
    let max_w = width as f32;
    let max_h = height as f32;
    let x0 = rect.x.floor().clamp(0.0, max_w) as i32;
    let y0 = rect.y.floor().clamp(0.0, max_h) as i32;
    let x1 = (rect.x + rect.width).ceil().clamp(0.0, max_w) as i32;
    let y1 = (rect.y + rect.height).ceil().clamp(0.0, max_h) as i32;
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    (w > 0 && h > 0).then_some((x0, y0, w, h))
}

fn resolve_wayland_socket_path(
    display: Option<&str>,
    runtime_dir: Option<&str>,
) -> Result<(String, PathBuf), FormaError> {
    let Some(display) = display.filter(|d| !d.trim().is_empty()) else {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            "WAYLAND_DISPLAY is unset; Wayland compositor unavailable",
        ));
    };
    let display_path = Path::new(display);
    if display_path.is_absolute() {
        if display_path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!(
                    "Invalid absolute WAYLAND_DISPLAY '{display}': path traversal ('..') is forbidden"
                ),
            ));
        }
        return Ok((display.to_owned(), display_path.to_path_buf()));
    }
    let mut comps = display_path.components();
    if !matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            format!("Invalid relative WAYLAND_DISPLAY '{display}': must be a single path segment"),
        ));
    }
    let Some(runtime_dir) = runtime_dir.filter(|r| !r.trim().is_empty()) else {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            format!("XDG_RUNTIME_DIR is unset for relative WAYLAND_DISPLAY '{display}'"),
        ));
    };
    let runtime_path = Path::new(runtime_dir);
    if !runtime_path.is_absolute() {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            format!("XDG_RUNTIME_DIR '{runtime_dir}' must be an absolute path"),
        ));
    }
    Ok((display.to_owned(), runtime_path.join(display_path)))
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
#[derive(Clone, Debug)]
struct WaylandGlobal {
    name: u32,
    interface: String,
    version: u32,
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
#[derive(Debug)]
struct WaylandWireClient {
    conn: crate::linux::ffi::wayland_ffi::WaylandUnixConn,
    next_id: u32,
    registry_id: u32,
    compositor_id: u32,
    compositor_version: u32,
    shm_id: u32,
    xdg_wm_base_id: u32,
    globals: Vec<WaylandGlobal>,
    xdg_surfaces: Vec<u32>,
    pending_buffers: Vec<u32>,
    recv_buf: Vec<u8>,
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
impl WaylandWireClient {
    fn connect_and_bind(socket_path: &Path) -> Result<(Self, WaylandProtocolState), FormaError> {
        let conn = crate::linux::ffi::wayland_ffi::WaylandUnixConn::connect(socket_path).map_err(
            |err| {
                forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    format!("Failed to connect Wayland compositor socket: {err}"),
                )
            },
        )?;
        let mut client = Self {
            conn,
            next_id: 2,
            registry_id: 0,
            compositor_id: 0,
            compositor_version: 0,
            shm_id: 0,
            xdg_wm_base_id: 0,
            globals: Vec::new(),
            xdg_surfaces: Vec::new(),
            pending_buffers: Vec::new(),
            recv_buf: Vec::new(),
        };
        let registry_id = client.alloc_id()?;
        client.registry_id = registry_id;
        client.send_req(
            WL_DISPLAY_ID,
            WL_DISPLAY_OP_GET_REGISTRY,
            &registry_id.to_le_bytes(),
        )?;
        client.roundtrip()?;

        let comp = client.find_global("wl_compositor").ok_or_else(|| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                "Wayland compositor missing required global wl_compositor",
            )
        })?;
        let shm = client.find_global("wl_shm").ok_or_else(|| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                "Wayland compositor missing required global wl_shm",
            )
        })?;
        let wm_base = client.find_global("xdg_wm_base").ok_or_else(|| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                "Wayland compositor missing required global xdg_wm_base",
            )
        })?;

        let comp_ver = comp.version.min(4);
        let shm_ver = shm.version.min(1);
        let wm_ver = wm_base.version.min(2);

        client.compositor_id = client.bind_global(comp.name, "wl_compositor", comp_ver)?;
        client.compositor_version = comp_ver;
        client.shm_id = client.bind_global(shm.name, "wl_shm", shm_ver)?;
        client.xdg_wm_base_id = client.bind_global(wm_base.name, "xdg_wm_base", wm_ver)?;
        client.roundtrip()?;

        let proto = WaylandProtocolState {
            compositor: true,
            xdg_wm_base: true,
            seat: client.find_global("wl_seat").is_some(),
            text_input_v3: client.find_global("zwp_text_input_v3").is_some(),
            data_device_manager: client.find_global("wl_data_device_manager").is_some(),
            logical_width: 0,
            logical_height: 0,
            scale_factor: 1,
        };
        Ok((client, proto))
    }

    fn alloc_id(&mut self) -> Result<u32, FormaError> {
        if self.next_id > MAX_CLIENT_OBJECT_ID {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland client object ID space exhausted".to_owned(),
            });
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        Ok(id)
    }

    fn find_global(&self, interface: &str) -> Option<WaylandGlobal> {
        self.globals
            .iter()
            .find(|g| g.interface == interface)
            .cloned()
    }

    fn send_req(&self, object_id: u32, opcode: u16, payload: &[u8]) -> Result<(), FormaError> {
        let frame = encode_request(object_id, opcode, payload)?;
        self.conn.send_bytes_with_fd(&frame, None)
    }

    fn send_req_with_fd(
        &self,
        object_id: u32,
        opcode: u16,
        payload: &[u8],
        fd: i32,
    ) -> Result<(), FormaError> {
        let frame = encode_request(object_id, opcode, payload)?;
        self.conn.send_bytes_with_fd(&frame, Some(fd))
    }

    fn bind_global(&mut self, name: u32, interface: &str, version: u32) -> Result<u32, FormaError> {
        let new_id = self.alloc_id()?;
        let mut payload = Vec::with_capacity(16 + interface.len());
        payload.extend_from_slice(&name.to_le_bytes());
        encode_wl_string(interface, &mut payload)?;
        payload.extend_from_slice(&version.to_le_bytes());
        payload.extend_from_slice(&new_id.to_le_bytes());
        self.send_req(self.registry_id, WL_REGISTRY_OP_BIND, &payload)?;
        Ok(new_id)
    }

    fn create_toplevel(&mut self, title: &str) -> Result<(u32, u32, u32), FormaError> {
        let wl_surface_id = self.alloc_id()?;
        self.send_req(
            self.compositor_id,
            WL_COMPOSITOR_OP_CREATE_SURFACE,
            &wl_surface_id.to_le_bytes(),
        )?;

        let xdg_surface_id = match self.alloc_id() {
            Ok(id) => id,
            Err(err) => {
                let _ = self.send_req(wl_surface_id, WL_SURFACE_OP_DESTROY, &[]);
                return Err(err);
            }
        };
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&xdg_surface_id.to_le_bytes());
        payload.extend_from_slice(&wl_surface_id.to_le_bytes());
        if let Err(err) = self.send_req(
            self.xdg_wm_base_id,
            XDG_WM_BASE_OP_GET_XDG_SURFACE,
            &payload,
        ) {
            let _ = self.send_req(wl_surface_id, WL_SURFACE_OP_DESTROY, &[]);
            return Err(err);
        }
        self.xdg_surfaces.push(xdg_surface_id);

        let xdg_toplevel_id = match self.alloc_id() {
            Ok(id) => id,
            Err(err) => {
                self.destroy_window_objects(wl_surface_id, xdg_surface_id, 0);
                return Err(err);
            }
        };
        if let Err(err) = self.send_req(
            xdg_surface_id,
            XDG_SURFACE_OP_GET_TOPLEVEL,
            &xdg_toplevel_id.to_le_bytes(),
        ) {
            self.destroy_window_objects(wl_surface_id, xdg_surface_id, 0);
            return Err(err);
        }
        if let Err(err) = self.set_toplevel_title(xdg_toplevel_id, title) {
            self.destroy_window_objects(wl_surface_id, xdg_surface_id, xdg_toplevel_id);
            return Err(err);
        }
        // Initial empty commit triggers xdg_surface.configure per xdg-shell spec.
        if let Err(err) = self.send_req(wl_surface_id, WL_SURFACE_OP_COMMIT, &[]) {
            self.destroy_window_objects(wl_surface_id, xdg_surface_id, xdg_toplevel_id);
            return Err(err);
        }
        if let Err(err) = self.roundtrip() {
            self.destroy_window_objects(wl_surface_id, xdg_surface_id, xdg_toplevel_id);
            return Err(err);
        }
        Ok((wl_surface_id, xdg_surface_id, xdg_toplevel_id))
    }

    fn set_toplevel_title(&self, xdg_toplevel_id: u32, title: &str) -> Result<(), FormaError> {
        let mut payload = Vec::with_capacity(8 + title.len());
        encode_wl_string(title, &mut payload)?;
        self.send_req(xdg_toplevel_id, XDG_TOPLEVEL_OP_SET_TITLE, &payload)
    }

    fn commit_shm_frame(
        &mut self,
        wl_surface_id: u32,
        rgba: &[u8],
        width: u32,
        height: u32,
        stride: usize,
        damage: &[Rect],
    ) -> Result<(), FormaError> {
        let w_i32 = i32::try_from(width).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland frame width {width} exceeds i32::MAX"),
        })?;
        let h_i32 = i32::try_from(height).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland frame height {height} exceeds i32::MAX"),
        })?;
        let stride_i32 = i32::try_from(stride).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland frame stride {stride} exceeds i32::MAX"),
        })?;
        let size_i32 = i32::try_from(rgba.len()).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland frame byte size {} exceeds i32::MAX", rgba.len()),
        })?;

        let mut memfd = crate::linux::ffi::wayland_ffi::ShmMemfd::create(rgba.len())?;
        memfd.write_argb8888_from_rgba(rgba)?;
        debug_assert_eq!(memfd.byte_len(), rgba.len());

        let pool_id = self.alloc_id()?;
        let mut pool_payload = Vec::with_capacity(8);
        pool_payload.extend_from_slice(&pool_id.to_le_bytes());
        pool_payload.extend_from_slice(&size_i32.to_le_bytes());
        self.send_req_with_fd(
            self.shm_id,
            WL_SHM_OP_CREATE_POOL,
            &pool_payload,
            memfd.raw_fd(),
        )?;

        let result = (|| {
            let buffer_id = self.alloc_id()?;
            let mut buf_payload = Vec::with_capacity(24);
            buf_payload.extend_from_slice(&buffer_id.to_le_bytes());
            buf_payload.extend_from_slice(&0i32.to_le_bytes()); // offset
            buf_payload.extend_from_slice(&w_i32.to_le_bytes());
            buf_payload.extend_from_slice(&h_i32.to_le_bytes());
            buf_payload.extend_from_slice(&stride_i32.to_le_bytes());
            buf_payload.extend_from_slice(&WL_SHM_FORMAT_ARGB8888.to_le_bytes());
            self.send_req(pool_id, WL_SHM_POOL_OP_CREATE_BUFFER, &buf_payload)?;

            let mut attach_payload = Vec::with_capacity(12);
            attach_payload.extend_from_slice(&buffer_id.to_le_bytes());
            attach_payload.extend_from_slice(&0i32.to_le_bytes()); // x
            attach_payload.extend_from_slice(&0i32.to_le_bytes()); // y
            if let Err(err) = self.send_req(wl_surface_id, WL_SURFACE_OP_ATTACH, &attach_payload) {
                let _ = self.send_req(buffer_id, WL_BUFFER_OP_DESTROY, &[]);
                return Err(err);
            }

            let damage_op = if self.compositor_version >= 4 {
                WL_SURFACE_OP_DAMAGE_BUFFER
            } else {
                WL_SURFACE_OP_DAMAGE
            };
            let send_damage = |x: i32, y: i32, w: i32, h: i32| -> Result<(), FormaError> {
                let mut dmg = Vec::with_capacity(16);
                dmg.extend_from_slice(&x.to_le_bytes());
                dmg.extend_from_slice(&y.to_le_bytes());
                dmg.extend_from_slice(&w.to_le_bytes());
                dmg.extend_from_slice(&h.to_le_bytes());
                self.send_req(wl_surface_id, damage_op, &dmg)
            };
            if damage.is_empty() {
                if let Err(err) = send_damage(0, 0, w_i32, h_i32) {
                    let _ = self.send_req(buffer_id, WL_BUFFER_OP_DESTROY, &[]);
                    return Err(err);
                }
            } else {
                for &rect in damage {
                    if let Some((x, y, w, h)) = clip_damage_rect(rect, w_i32, h_i32)
                        && let Err(err) = send_damage(x, y, w, h)
                    {
                        let _ = self.send_req(buffer_id, WL_BUFFER_OP_DESTROY, &[]);
                        return Err(err);
                    }
                }
            }

            if let Err(err) = self.send_req(wl_surface_id, WL_SURFACE_OP_COMMIT, &[]) {
                let _ = self.send_req(buffer_id, WL_BUFFER_OP_DESTROY, &[]);
                return Err(err);
            }
            // Wait for wl_buffer.release before destroying committed buffers; bound queue defensively.
            if self.pending_buffers.len() >= MAX_PENDING_BUFFERS {
                let oldest = self.pending_buffers.remove(0);
                let _ = self.send_req(oldest, WL_BUFFER_OP_DESTROY, &[]);
            }
            self.pending_buffers.push(buffer_id);
            self.roundtrip()
        })();

        let _ = self.send_req(pool_id, WL_SHM_POOL_OP_DESTROY, &[]);
        drop(memfd);
        result
    }

    fn destroy_window_objects(
        &mut self,
        wl_surface_id: u32,
        xdg_surface_id: u32,
        xdg_toplevel_id: u32,
    ) {
        if xdg_toplevel_id != 0 {
            let _ = self.send_req(xdg_toplevel_id, XDG_TOPLEVEL_OP_DESTROY, &[]);
        }
        if xdg_surface_id != 0 {
            let _ = self.send_req(xdg_surface_id, XDG_SURFACE_OP_DESTROY, &[]);
            self.xdg_surfaces.retain(|&id| id != xdg_surface_id);
        }
        if wl_surface_id != 0 {
            let _ = self.send_req(wl_surface_id, WL_SURFACE_OP_DESTROY, &[]);
        }
        if self.xdg_surfaces.is_empty() {
            let pending = core::mem::take(&mut self.pending_buffers);
            for buf_id in pending {
                let _ = self.send_req(buf_id, WL_BUFFER_OP_DESTROY, &[]);
            }
        }
    }

    fn roundtrip(&mut self) -> Result<(), FormaError> {
        let cb_id = self.alloc_id()?;
        self.send_req(WL_DISPLAY_ID, WL_DISPLAY_OP_SYNC, &cb_id.to_le_bytes())?;

        let mut chunk = [0u8; 4096];
        for _ in 0..MAX_ROUNDTRIP_READS {
            let n = self.conn.recv_bytes(&mut chunk)?;
            self.recv_buf.extend_from_slice(&chunk[..n]);
            let (events, consumed) = decode_events(&self.recv_buf)?;
            self.recv_buf.drain(..consumed);

            let mut done = false;
            for ev in events {
                if ev.object_id == WL_DISPLAY_ID {
                    match ev.opcode {
                        WL_DISPLAY_EV_ERROR => {
                            let mut off = 0;
                            let target_obj = read_u32_le(&ev.payload, &mut off).unwrap_or(0);
                            let code = read_u32_le(&ev.payload, &mut off).unwrap_or(0);
                            let message = read_wl_string(&ev.payload, &mut off)
                                .unwrap_or_else(|_| "<unreadable error>".to_owned());
                            return Err(FormaError::InvalidOperation {
                                reason: format!(
                                    "wl_display.error object={target_obj} code={code}: {message}"
                                ),
                            });
                        }
                        WL_DISPLAY_EV_DELETE_ID => {
                            let mut off = 0;
                            let _ = read_u32_le(&ev.payload, &mut off);
                        }
                        _ => {}
                    }
                } else if ev.object_id == self.registry_id && ev.opcode == WL_REGISTRY_EV_GLOBAL {
                    let mut off = 0;
                    let name = read_u32_le(&ev.payload, &mut off)?;
                    let interface = read_wl_string(&ev.payload, &mut off)?;
                    let version = read_u32_le(&ev.payload, &mut off)?;
                    self.globals.push(WaylandGlobal {
                        name,
                        interface,
                        version,
                    });
                } else if self.xdg_wm_base_id != 0
                    && ev.object_id == self.xdg_wm_base_id
                    && ev.opcode == XDG_WM_BASE_EV_PING
                {
                    let mut off = 0;
                    let serial = read_u32_le(&ev.payload, &mut off)?;
                    self.send_req(
                        self.xdg_wm_base_id,
                        XDG_WM_BASE_OP_PONG,
                        &serial.to_le_bytes(),
                    )?;
                } else if self.xdg_surfaces.contains(&ev.object_id)
                    && ev.opcode == XDG_SURFACE_EV_CONFIGURE
                {
                    let mut off = 0;
                    let serial = read_u32_le(&ev.payload, &mut off)?;
                    self.send_req(
                        ev.object_id,
                        XDG_SURFACE_OP_ACK_CONFIGURE,
                        &serial.to_le_bytes(),
                    )?;
                } else if ev.opcode == WL_BUFFER_EV_RELEASE
                    && let Some(pos) = self
                        .pending_buffers
                        .iter()
                        .position(|&id| id == ev.object_id)
                {
                    self.pending_buffers.swap_remove(pos);
                    let _ = self.send_req(ev.object_id, WL_BUFFER_OP_DESTROY, &[]);
                } else if ev.object_id == cb_id && ev.opcode == WL_CALLBACK_EV_DONE {
                    done = true;
                }
            }
            if done {
                return Ok(());
            }
        }
        Err(FormaError::InvalidOperation {
            reason: "Wayland roundtrip exceeded read iteration bound".to_owned(),
        })
    }
}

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
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    wl_surface_id: u32,
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    xdg_surface_id: u32,
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    xdg_toplevel_id: u32,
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
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    wire: Option<WaylandWireClient>,
    wire_frames_committed: u64,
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
            #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
            wire: None,
            wire_frames_committed: 0,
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
            let (wire, proto) = WaylandWireClient::connect_and_bind(&socket_path)?;
            let mut surface = Self::new();
            surface.protocol = proto;
            surface.wire = Some(wire);
            Ok(surface)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!(
                    "Wayland native socket transport requires target_os=linux and feature linux-wayland (display='{display_name}', socket='{}')",
                    socket_path.display()
                ),
            ))
        }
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
        let (wl_surface_id, xdg_surface_id, xdg_toplevel_id, scale) = {
            let scale = spec.scale_factor.round().max(1.0) as u32;
            let Some(wire) = self.wire.as_mut() else {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            };
            let (wl_surface_id, xdg_surface_id, xdg_toplevel_id) =
                wire.create_toplevel(&spec.title)?;
            (wl_surface_id, xdg_surface_id, xdg_toplevel_id, scale)
        };
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = spec;
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let phys_w = spec.width.max(1).saturating_mul(scale);
            let phys_h = spec.height.max(1).saturating_mul(scale);
            let mut shm = match WaylandShmBuffer::new(phys_w, phys_h) {
                Ok(buf) => buf,
                Err(err) => {
                    if let Some(wire) = self.wire.as_mut() {
                        wire.destroy_window_objects(wl_surface_id, xdg_surface_id, xdg_toplevel_id);
                    }
                    return Err(err);
                }
            };
            shm.wl_surface_id = wl_surface_id;
            shm.xdg_surface_id = xdg_surface_id;
            shm.xdg_toplevel_id = xdg_toplevel_id;
            self.protocol.logical_width = spec.width.max(1);
            self.protocol.logical_height = spec.height.max(1);
            self.protocol.scale_factor = scale;
            Ok(self.core.insert_window(shm, spec, true))
        }
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        let wire_ids = self.core.close_window_checked(id, "Wayland")?.map(|entry| {
            let ids = (
                entry.handle.wl_surface_id,
                entry.handle.xdg_surface_id,
                entry.handle.xdg_toplevel_id,
            );
            entry.handle.wl_surface_id = 0;
            entry.handle.xdg_surface_id = 0;
            entry.handle.xdg_toplevel_id = 0;
            ids
        });
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let (Some(wire), Some((wl_surface_id, xdg_surface_id, xdg_toplevel_id))) =
            (self.wire.as_mut(), wire_ids)
        {
            wire.destroy_window_objects(wl_surface_id, xdg_surface_id, xdg_toplevel_id);
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = self.core.close_window_checked(id, "Wayland")?;
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let entry = self.core.set_title_checked(id, title, "Wayland")?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let toplevel_id = entry.handle.xdg_toplevel_id;
            if let Some(wire) = self.wire.as_ref()
                && toplevel_id != 0
            {
                wire.set_toplevel_title(toplevel_id, title)?;
            }
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        let _ = entry;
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
        if self.is_compositor_connected() {
            PlatformCapabilities::PRESENT_PIXELS
        } else {
            PlatformCapabilities::NONE
        }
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
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { .. } => {
                return Err(forma_runtime::capability_denied(
                    "platform.linux.wayland",
                    "WaylandWindowSurface falls back to wl_shm when GPU compositor is unavailable",
                ));
            }
        };
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        let (wl_surface_id, stride, expected) = {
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
            (
                entry.handle.wl_surface_id,
                entry.handle.stride,
                entry.handle.byte_len(),
            )
        };
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = (window, &pixels, &damage);
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut()
            && wl_surface_id != 0
        {
            wire.commit_shm_frame(
                wl_surface_id,
                &pixels.rgba[..expected],
                pixels.width,
                pixels.height,
                stride,
                &damage,
            )?;
            self.wire_frames_committed = self.wire_frames_committed.saturating_add(1);
        }
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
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
        let mut shm = WaylandShmBuffer::new(100, 50).unwrap();
        assert_eq!(shm.size(), (100, 50));

        // Resize to 2x HiDPI 120x60 -> 240x120 physical pixels.
        shm.resize(240, 120).unwrap();
        assert_eq!(shm.size(), (240, 120));

        let damage_rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 15.0,
        };
        let rgba = vec![0xAA; 240 * 120 * 4];
        shm.commit_rgba(&rgba, 240, 120, &[damage_rect]).unwrap();
        assert_eq!(shm.commit_count(), 1);
        assert_eq!(shm.take_damage(), vec![damage_rect]);
        assert!(shm.take_damage().is_empty());
    }

    #[test]
    fn wayland_disconnected_surface_reports_empty_caps_and_denies_open_present() {
        let mut surface = WaylandWindowSurface::new();
        assert!(!surface.is_compositor_connected());
        assert!(surface.capabilities().is_empty());
        assert!(matches!(
            surface.open(&WindowSpec::new("wayland-test", 100, 50)),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.present_frame(
                WindowId(1),
                PresentFrame::CpuPixels {
                    pixels: Arc::new(PixelBuffer {
                        width: 2,
                        height: 2,
                        rgba: vec![0; 16],
                    }),
                    damage: Vec::new(),
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.close(WindowId(99)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_title(WindowId(99), "x"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.request_redraw(WindowId(99)),
            Err(FormaError::InvalidOperation { .. })
        ));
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
        for (display, runtime_dir) in [
            (None, None),
            (Some("   "), Some("/tmp")),
            (Some("wayland-0"), Some("   ")),
            (Some("wayland-0"), Some("relative/dir")),
            (Some("../wayland-0"), Some("/tmp")),
            (Some("../../tmp/x.sock"), Some("/tmp")),
            (Some("/tmp/../wayland-0"), Some("/tmp")),
            (Some("sub/wayland-0"), Some("/tmp")),
        ] {
            assert!(
                matches!(
                    resolve_wayland_socket_path(display, runtime_dir),
                    Err(FormaError::CapabilityDenied { .. })
                ),
                "expected resolve_wayland_socket_path to reject display={display:?} runtime_dir={runtime_dir:?}"
            );
            assert!(matches!(
                WaylandWindowSurface::connect_display_with(display, runtime_dir),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        assert!(matches!(
            WaylandWindowSurface::connect_display_with(
                Some("nonexistent-forma-wl.sock"),
                Some("/tmp")
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn wayland_wire_codec_encodes_and_decodes_frames_with_padding() {
        // wl_display.get_registry(new_id = 2)
        let get_reg = encode_request(
            WL_DISPLAY_ID,
            WL_DISPLAY_OP_GET_REGISTRY,
            &2u32.to_le_bytes(),
        )
        .unwrap();
        assert_eq!(get_reg.len(), 12);
        assert_eq!(
            &get_reg,
            &[
                0x01, 0x00, 0x00, 0x00, // object_id = 1
                0x01, 0x00, 0x0c, 0x00, // opcode = 1, size = 12
                0x02, 0x00, 0x00, 0x00, // new_id = 2
            ]
        );

        // wl_registry.bind string padding ("wl_shm" -> len 7 with NUL, padded to 8).
        let mut bind_payload = Vec::new();
        bind_payload.extend_from_slice(&7u32.to_le_bytes());
        encode_wl_string("wl_shm", &mut bind_payload).unwrap();
        bind_payload.extend_from_slice(&1u32.to_le_bytes());
        bind_payload.extend_from_slice(&3u32.to_le_bytes());
        assert_eq!(bind_payload.len(), 4 + 4 + 8 + 4 + 4);
        assert_eq!(&bind_payload[4..8], &7u32.to_le_bytes());
        assert_eq!(&bind_payload[8..16], b"wl_shm\0\0");

        let bind_frame = encode_request(2, WL_REGISTRY_OP_BIND, &bind_payload).unwrap();
        assert_eq!(bind_frame.len(), 32);

        // Decode concatenated get_registry + xdg_wm_base.ping + incomplete trailing header.
        let ping = encode_request(5, XDG_WM_BASE_EV_PING, &0x42u32.to_le_bytes()).unwrap();
        let mut stream = Vec::new();
        stream.extend_from_slice(&get_reg);
        stream.extend_from_slice(&ping);
        stream.extend_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00]); // claims 16 B, only 8 B present
        let (events, consumed) = decode_events(&stream).unwrap();
        assert_eq!(consumed, get_reg.len() + ping.len());
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].object_id, WL_DISPLAY_ID);
        assert_eq!(events[0].opcode, WL_DISPLAY_OP_GET_REGISTRY);
        assert_eq!(events[0].payload, 2u32.to_le_bytes());
        assert_eq!(events[1].object_id, 5);
        assert_eq!(events[1].opcode, XDG_WM_BASE_EV_PING);
        assert_eq!(events[1].payload, 0x42u32.to_le_bytes());

        // Reject malformed size < 8 and misaligned size % 4 != 0.
        let too_small = [0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00];
        assert!(matches!(
            decode_events(&too_small),
            Err(FormaError::InvalidOperation { .. })
        ));
        let misaligned = [0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0a, 0x00, 0x00, 0x00];
        assert!(matches!(
            decode_events(&misaligned),
            Err(FormaError::InvalidOperation { .. })
        ));
        // Unaligned request payload is rejected.
        assert!(matches!(
            encode_request(1, 0, &[1, 2, 3]),
            Err(FormaError::InvalidOperation { .. })
        ));
        // Embedded NUL byte in wl_string is rejected.
        let mut nul_buf = Vec::new();
        assert!(matches!(
            encode_wl_string("a\0b", &mut nul_buf),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    #[test]
    fn wayland_live_compositor_shm_roundtrip_when_display_available() {
        if std::env::var("WAYLAND_DISPLAY")
            .unwrap_or_default()
            .is_empty()
        {
            return;
        }
        let mut surface = WaylandWindowSurface::connect_display().unwrap();
        assert!(surface.is_compositor_connected());
        assert!(surface.protocol_state().is_ready());

        let mut spec = WindowSpec::new("forma-live-wl", 320, 240);
        spec.scale_factor = 1.0;
        let id = surface.open(&spec).unwrap();

        let frame1 = PixelBuffer {
            width: 320,
            height: 240,
            rgba: vec![0x44; 320 * 240 * 4],
        };
        assert_eq!(
            surface
                .present_frame(
                    id,
                    PresentFrame::CpuPixels {
                        pixels: Arc::new(frame1),
                        damage: Vec::new(),
                    },
                )
                .unwrap(),
            PresentOutcome::PresentedFull
        );

        let frame2 = PixelBuffer {
            width: 320,
            height: 240,
            rgba: vec![0x88; 320 * 240 * 4],
        };
        let dmg = Rect {
            x: 16.0,
            y: 16.0,
            width: 64.0,
            height: 48.0,
        };
        assert_eq!(
            surface
                .present_frame(
                    id,
                    PresentFrame::CpuPixels {
                        pixels: Arc::new(frame2),
                        damage: vec![dmg],
                    },
                )
                .unwrap(),
            PresentOutcome::PresentedPartial { rects: 1 }
        );
        assert_eq!(surface.wire_frames_committed(), 2);

        surface.resize_window(id, 400, 300, 1).unwrap();
        let frame3 = PixelBuffer {
            width: 400,
            height: 300,
            rgba: vec![0xCC; 400 * 300 * 4],
        };
        assert_eq!(
            surface
                .present_frame(
                    id,
                    PresentFrame::CpuPixels {
                        pixels: Arc::new(frame3),
                        damage: Vec::new(),
                    },
                )
                .unwrap(),
            PresentOutcome::PresentedFull
        );
        assert_eq!(surface.wire_frames_committed(), 3);

        surface.set_title(id, "forma-live-wl-renamed").unwrap();
        surface.close(id).unwrap();
        assert!(!surface.is_open(id));
    }
}

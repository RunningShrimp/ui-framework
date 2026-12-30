#![allow(unsafe_code)]
//! Linux Wayland 原生指针提取与 `wgpu` 表面挂接的唯一 `unsafe` 隔离边界（ADR-018）。

use wayland_client::protocol::wl_surface;
use wayland_client::{Connection, Proxy};

#[cfg(feature = "gpu")]
use forma_kernel::FormaError;

/// 从 `client_system` 的 `wayland-client` 句柄提取原始 `(wl_display, wl_surface)` 指针。
///
/// 若底层 libwayland 句柄为空或对象已销毁，对应分量返回 `0`。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn wayland_raw_handles(
    conn: &Connection,
    surface: &wl_surface::WlSurface,
) -> (u64, u64) {
    let display_ptr = conn.backend().display_ptr() as usize as u64;
    let surface_ptr = surface.id().as_ptr() as usize as u64;
    (display_ptr, surface_ptr)
}

/// 安全形状包装器（对齐 `macos/surface.rs` 与 `win32/surface.rs`），将
/// [`forma_render::GpuWindowBackend`] 挂接到存活的 Wayland 表面。
///
/// 析构顺序不变量：`WaylandWindowSurface` 必须将 `gpu_backends` 声明在 `wire` **之前**，
/// 且 `close(id)` / `disconnect_wire()` 必须在调用 `wl_surface.destroy()` 或置 `wire = None`
/// **之前**移除/清空 `gpu_backends`。
#[cfg(feature = "gpu")]
pub(super) fn attach_gpu_window(
    conn: &Connection,
    surface: &wl_surface::WlSurface,
    width: u16,
    height: u16,
) -> Result<forma_render::GpuWindowBackend, FormaError> {
    let (display_ptr, surface_ptr) = wayland_raw_handles(conn, surface);
    if display_ptr == 0 || surface_ptr == 0 {
        return Err(forma_runtime::capability_denied(
            "render-gpu-window",
            "Wayland raw display or surface pointer is null",
        ));
    }
    let source = forma_render::GpuSurfaceSource::WaylandSurface {
        display_ptr,
        surface_ptr,
    };
    // SAFETY: `conn` and `surface` are owned by `WaylandWindowSurface::wire`; `gpu_backends`
    // is declared strictly before `wire` and explicitly cleared/removed in `disconnect_wire()`
    // and `close(id)` before `wl_surface.destroy()` or dropping `Connection`. Both pointers are
    // verified non-zero above and inside `GpuSurfaceSource::validate_handle`.
    unsafe { forma_render::GpuWindowBackend::attach(source, width, height) }
}

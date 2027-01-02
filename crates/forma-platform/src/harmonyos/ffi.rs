//! OHOS 原生 CAPI 绑定(全部 `unsafe` 集中于此;ADR-008/018 受控破例)。
//!
//! 涵盖:
//! - `OH_ArkUI_SurfaceHolder` 表面生命周期回调与 `VK_OHOS_SURFACE` 探测回退(`SPEC-V3-03-R1`);
//! - `OH_NativeWindow` + POSIX `mmap`/`munmap`/`poll`/`close` CPU 回退提交;
//! - `OH_InputMethod` 与 `OH_ArkUI_AccessibilityProvider` CAPI 桥接(`SPEC-V3-03-R2`)。
#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use forma_kernel::{FormaError, PixelBuffer};

use crate::OpaqueWindowHandle;

use crate::harmonyos::framebuffer::{
    NativeRegionRect, OHOS_INVALID_TICK_SENTINEL, OhosFlushStats, OhosVsyncFfi,
    abort_buffer_if_non_null, copy_rgba_damage_regions_by_stride, copy_rgba_rows_by_stride,
    flush_with_damage_region,
};
use crate::harmonyos::ime_a11y::{
    ImeCursorRect, OhosA11yElement, OhosA11yInput, map_ohos_a11y_action, packed_element_id_to_i32,
    scale_a11y_rect_to_px,
};

/// OHOS 原生窗口句柄(不透明)。
pub type OHNativeWindow = c_void;
/// OHOS 原生窗口缓冲句柄(不透明)。
pub type OHNativeWindowBuffer = c_void;

pub(crate) use crate::harmonyos::framebuffer::OH_NATIVE_WINDOW_SUCCESS;
/// `PROT_READ | PROT_WRITE`。
pub const PROT_READ_WRITE: c_int = 0x3;
/// `MAP_SHARED`。
pub const MAP_SHARED: c_int = 0x1;
/// `MAP_FAILED`。
pub const MAP_FAILED: *mut c_void = !0usize as *mut c_void;
/// POSIX `POLLIN`(同步栅栏可读即已发信号)。
pub const POLLIN: i16 = 0x0001;
/// Linux/OHOS musl `EINTR`。
pub const EINTR: c_int = 4;

/// POSIX `struct pollfd`。
#[repr(C)]
pub struct PollFd {
    /// 目标文件描述符。
    pub fd: c_int,
    /// 关心事件掩码。
    pub events: i16,
    /// 返回事件掩码。
    pub revents: i16,
}

/// 从裸 `OHNativeWindow*` 构造安全不透明句柄(空指针返回 `None`)。
///
/// # Safety
/// 调用方须保证非空指针指向有效的 `OHNativeWindow` 实例并在挂接期间存活。
#[must_use]
// SAFETY: caller guarantees any non-null `ptr` points to a live `OHNativeWindow` for the attach lifetime.
pub unsafe fn window_handle_from_raw(ptr: *mut OHNativeWindow) -> Option<OpaqueWindowHandle> {
    OpaqueWindowHandle::from_raw_addr(ptr as usize)
}

/// 请求缓冲、等待 `fence_fd`、映射并写入 RGBA 像素(可选局部脏区)后提交。
///
/// `PENDING-HARDWARE-OHOS`: 在三缓冲 `BufferQueue` 上,出队缓冲通常持有第 `N-3` 帧内容;
/// 若无 buffer-age 追踪或滚动脏区并集,局部 CPU 上传可能保留 `N-2`/`N-1` 帧残留像素,
/// 须在真机上复核(首帧与 resize 仍经 `PresentPlanner` 走整帧提交)。
pub(crate) fn flush_frame(
    window: OpaqueWindowHandle,
    frame: &PixelBuffer,
    damage: Option<&[NativeRegionRect]>,
    fence_timeout_ms: i32,
) -> Result<OhosFlushStats, FormaError> {
    let rect_buf: Vec<NativeRegionRect> = damage
        .map(|raw| raw.iter().copied().filter(|r| r.w > 0 && r.h > 0).collect())
        .unwrap_or_default();
    if damage.is_some() && rect_buf.is_empty() {
        return Ok(OhosFlushStats {
            bytes_copied: 0,
            rect_count: 0,
            skipped: true,
        });
    }
    let active_damage: Option<&[NativeRegionRect]> = damage.map(|_| rect_buf.as_slice());

    let native_window = window.addr() as *mut OHNativeWindow;
    let mut buffer: *mut OHNativeWindowBuffer = ptr::null_mut();
    let mut fence_fd: i32 = -1;
    // SAFETY: `native_window` 由 `attach_window` 传入并保证在窗口打开期间有效。
    let status = unsafe {
        OH_NativeWindow_NativeWindowRequestBuffer(native_window, &mut buffer, &mut fence_fd)
    };
    if status != OH_NATIVE_WINDOW_SUCCESS || buffer.is_null() {
        if fence_fd >= 0 {
            // SAFETY: `fence_fd >= 0` was returned by `RequestBuffer` and is exclusively owned here.
            unsafe { close(fence_fd) };
        }
        return Err(FormaError::InvalidOperation {
            reason: format!("RequestBuffer 失败({status})"),
        });
    }

    let window_addr = native_window as usize;
    let buffer_addr = buffer as usize;
    let abort_cb = |win: usize, buf: usize| {
        // SAFETY: `abort_buffer_if_non_null` checks `win != 0 && buf != 0` and forwards the exact
        // `(window_addr, buffer_addr)` from `flush_frame`, preserving provenance of live
        // `native_window` and the checked-out, un-flushed/un-aborted `buffer` from `RequestBuffer`.
        unsafe {
            OH_NativeWindow_NativeWindowAbortBuffer(
                win as *mut OHNativeWindow,
                buf as *mut OHNativeWindowBuffer,
            )
        }
    };

    // 写入映射缓冲前必须先等待并关闭 fence_fd,确保上一个消费者已释放该缓冲。
    if let Err(err) = wait_and_close_fence(fence_fd, fence_timeout_ms) {
        let _ = abort_buffer_if_non_null(window_addr, buffer_addr, abort_cb);
        return Err(err);
    }

    // fence_fd 已等待并关闭,必须向 FlushBuffer 传入 -1。
    flush_with_damage_region(
        window_addr,
        buffer_addr,
        active_damage,
        |rects| write_buffer(buffer, frame, rects),
        |win, buf, rects| {
            let mut local = rects.to_vec();
            let region = if local.is_empty() {
                Region {
                    rectangles: ptr::null_mut(),
                    rect_number: 0,
                }
            } else {
                let Ok(rect_number) = i32::try_from(local.len()) else {
                    return -1;
                };
                Region {
                    rectangles: local.as_mut_ptr(),
                    rect_number,
                }
            };
            // SAFETY: `flush_or_abort_buffer` verified `win != 0 && buf != 0` and preserves
            // `(window_addr, buffer_addr)` provenance for live `native_window` and checked-out
            // `buffer`; `local` lives on stack for the sync call per `external_window.h`.
            unsafe {
                OH_NativeWindow_NativeWindowFlushBuffer(
                    win as *mut OHNativeWindow,
                    buf as *mut OHNativeWindowBuffer,
                    -1,
                    region,
                )
            }
        },
        abort_cb,
    )
}

fn write_buffer(
    buffer: *mut OHNativeWindowBuffer,
    frame: &PixelBuffer,
    damage: Option<&[NativeRegionRect]>,
) -> Result<usize, FormaError> {
    // SAFETY: `buffer` 由 `RequestBuffer` 返回且未 Abort/Flush。
    let handle_ptr = unsafe { OH_NativeWindow_GetBufferHandleFromNative(buffer) };
    if handle_ptr.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "OH_NativeWindow_GetBufferHandleFromNative 返回空指针".to_owned(),
        });
    }
    // SAFETY: `handle_ptr` was checked non-null and originates from a live `OHNativeWindowBuffer`.
    let handle = unsafe { &*handle_ptr };
    let stride = handle.stride.max(0) as usize;
    let map_len = handle.size.max(0) as usize;
    if map_len == 0 || handle.fd < 0 {
        return Err(FormaError::InvalidOperation {
            reason: "BufferHandle 大小或 fd 非法".to_owned(),
        });
    }
    // SAFETY: `handle.fd >= 0` and `map_len > 0` come from a live `BufferHandle`; mapping is unmapped below.
    let mapped = unsafe {
        mmap(
            ptr::null_mut(),
            map_len,
            PROT_READ_WRITE,
            MAP_SHARED,
            handle.fd,
            0,
        )
    };
    if mapped.is_null() || mapped == MAP_FAILED {
        return Err(FormaError::InvalidOperation {
            reason: "mmap 鸿蒙窗口缓冲失败".to_owned(),
        });
    }
    // SAFETY: `mmap` succeeded for `map_len` writable bytes and `dst` is dropped before `munmap`.
    let dst = unsafe { std::slice::from_raw_parts_mut(mapped.cast::<u8>(), map_len) };
    let copy_res = match damage {
        None => copy_rgba_rows_by_stride(&frame.rgba, frame.width, frame.height, dst, stride)
            .and_then(|()| {
                (frame.width as usize)
                    .checked_mul(frame.height as usize)
                    .and_then(|px| px.checked_mul(4))
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: "OHOS 整帧字节数计算溢出".to_owned(),
                    })
            }),
        Some(rects) => copy_rgba_damage_regions_by_stride(
            &frame.rgba,
            frame.width,
            frame.height,
            rects,
            dst,
            stride,
        ),
    };
    // SAFETY: `mapped` and `map_len` match the live `mmap` call above; `dst` is no longer used.
    unsafe { munmap(mapped, map_len) };
    copy_res
}

/// OHOS `BufferHandle` 公共前缀(对齐 OpenHarmony `graphic_surface/buffer_handle.h`)。
#[repr(C)]
pub struct BufferHandle {
    /// 文件描述符(共享内存 fd)。
    pub fd: i32,
    /// 缓冲宽(像素)。
    pub width: i32,
    /// 行跨距(字节)。
    pub stride: i32,
    /// 缓冲高(像素)。
    pub height: i32,
    /// 字节总大小。
    pub size: i32,
    /// 像素格式。
    pub format: i32,
    /// 使用标志。
    pub usage: u64,
    /// 虚拟地址(若已映射)。
    pub vir_addr: *mut c_void,
}

/// OHOS 脏区描述(对齐 OpenHarmony `native_window/external_window.h` 的 `Region`)。
#[repr(C)]
pub struct Region {
    /// 脏矩形数组指针(对应 `rects`;可空 = 全帧)。
    pub rectangles: *mut Rect,
    /// 数组长度(对应 `rectNumber`;0 = 全帧)。
    pub rect_number: i32,
}

/// OHOS 原生矩形(与 [`NativeRegionRect`] 共享唯一 `#[repr(C)]` 定义)。
pub use crate::harmonyos::framebuffer::NativeRegionRect as Rect;

#[link(name = "native_window")]
unsafe extern "C" {
    /// 通过生产者接口请求一块缓冲(out: buffer + fence_fd)。
    pub fn OH_NativeWindow_NativeWindowRequestBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut *mut OHNativeWindowBuffer,
        fence_fd: *mut i32,
    ) -> i32;

    /// 从 `OHNativeWindowBuffer` 获取底层 `BufferHandle`。
    pub fn OH_NativeWindow_GetBufferHandleFromNative(
        buffer: *mut OHNativeWindowBuffer,
    ) -> *mut BufferHandle;

    /// 归还缓冲并提交。
    pub fn OH_NativeWindow_NativeWindowFlushBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut OHNativeWindowBuffer,
        fence_fd: i32,
        region: Region,
    ) -> i32;

    /// 取消已请求但未提交的缓冲(失败路径归还资源)。
    pub fn OH_NativeWindow_NativeWindowAbortBuffer(
        window: *mut OHNativeWindow,
        buffer: *mut OHNativeWindowBuffer,
    ) -> i32;
}

unsafe extern "C" {
    /// POSIX `mmap`。
    pub fn mmap(
        addr: *mut c_void,
        length: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;

    /// POSIX `munmap`。
    pub fn munmap(addr: *mut c_void, length: usize) -> c_int;

    /// POSIX `close`(关闭 `fence_fd`)。
    pub fn close(fd: c_int) -> c_int;

    /// POSIX `poll`(等待同步栅栏 `fence_fd` 就绪)。
    pub fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
}

// ---------------------------------------------------------------------------
// OH_ArkUI_SurfaceHolder & VK_OHOS_SURFACE (SPEC-V3-03-R1)
// ---------------------------------------------------------------------------

/// `OH_ArkUI_SurfaceHolder` 不透明句柄。
pub type ArkUISurfaceHolder = c_void;

#[cfg(all(target_os = "linux", target_env = "ohos"))]
#[link(name = "ace_ndk.z")]
unsafe extern "C" {
    /// 获取底层 `OHNativeWindow`(API 19+ 符号名为 `OH_ArkUI_XComponent_GetNativeWindow`)。
    pub fn OH_ArkUI_XComponent_GetNativeWindow(
        holder: *mut ArkUISurfaceHolder,
    ) -> *mut OHNativeWindow;
}

const VK_MAX_EXTENSION_NAME_SIZE: usize = 256;
const VK_SUCCESS: i32 = 0;
const VK_INCOMPLETE: i32 = 5;
const MAX_VULKAN_INSTANCE_EXTS: u32 = 4096;
const VK_OHOS_SURFACE_EXT_NAME: &std::ffi::CStr = c"VK_OHOS_surface";

#[repr(C)]
#[derive(Clone, Copy)]
struct VkExtensionProperties {
    // `u8` matches C `char` size/align (1/1) without platform signedness casts.
    extension_name: [u8; VK_MAX_EXTENSION_NAME_SIZE],
    #[allow(dead_code)]
    spec_version: u32,
}

const _: () = {
    assert!(std::mem::size_of::<VkExtensionProperties>() == 260);
    assert!(std::mem::offset_of!(VkExtensionProperties, extension_name) == 0);
    assert!(std::mem::offset_of!(VkExtensionProperties, spec_version) == 256);
};

type PfnVkCreateSurfaceOhos =
    unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void, *mut u64) -> i32;
type PfnVkEnumerateInstanceExtensionProperties =
    unsafe extern "C" fn(*const c_char, *mut u32, *mut VkExtensionProperties) -> i32;

struct DlHandleGuard(*mut c_void);

impl Drop for DlHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `dlopen` and no loaded function pointer
            // escapes the guard's scope.
            unsafe {
                let _ = dlclose(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

static VULKAN_OHOS_PROBE: OnceLock<Result<(), String>> = OnceLock::new();

fn run_vulkan_ohos_probe() -> Result<(), String> {
    // SAFETY: static NUL-terminated library name and verified `RTLD_LAZY` (1).
    let raw = unsafe { dlopen(c"libvulkan.so".as_ptr(), RTLD_LAZY) };
    if raw.is_null() {
        return Err("libvulkan.so unavailable via dlopen".to_owned());
    }
    let guard = DlHandleGuard(raw);

    // SAFETY: `guard.0` is non-null from `dlopen`; symbol names are static NUL-terminated C strings.
    let create_surface: Option<PfnVkCreateSurfaceOhos> =
        unsafe { load_sym(guard.0, c"vkCreateSurfaceOHOS") };
    if create_surface.is_none() {
        let reason = "libvulkan.so missing required surface creation symbol".to_owned();
        return Err(reason);
    }
    // SAFETY: `guard.0` is non-null from `dlopen`; symbol name is a static NUL-terminated C string.
    let enumerate: Option<PfnVkEnumerateInstanceExtensionProperties> =
        unsafe { load_sym(guard.0, c"vkEnumerateInstanceExtensionProperties") };
    let Some(enumerate) = enumerate else {
        return Err("libvulkan.so missing vkEnumerateInstanceExtensionProperties".to_owned());
    };

    for _attempt in 0..2 {
        let mut count: u32 = 0;
        // SAFETY: `pLayerName` is NULL (allowed by Vulkan §4.2), `count` is a valid stack
        // out-param, and `pProperties` is NULL to query extension count.
        let count_rc = unsafe { enumerate(ptr::null(), &mut count, ptr::null_mut()) };
        if count_rc != VK_SUCCESS {
            return Err(format!(
                "vkEnumerateInstanceExtensionProperties(count) failed rc={count_rc}"
            ));
        }
        if count == 0 {
            return Err(
                "vkEnumerateInstanceExtensionProperties reported zero extensions".to_owned(),
            );
        }
        if count > MAX_VULKAN_INSTANCE_EXTS {
            return Err(format!(
                "vkEnumerateInstanceExtensionProperties count {count} exceeds cap {MAX_VULKAN_INSTANCE_EXTS}"
            ));
        }
        let mut props = vec![
            VkExtensionProperties {
                extension_name: [0; VK_MAX_EXTENSION_NAME_SIZE],
                spec_version: 0,
            };
            count as usize
        ];
        // SAFETY: `props` holds `count` (> 0) writable `VkExtensionProperties` matching the ABI
        // statically asserted above.
        let fill_rc = unsafe { enumerate(ptr::null(), &mut count, props.as_mut_ptr()) };
        match fill_rc {
            VK_SUCCESS => {
                let written = props.len().min(count as usize);
                let found = props[..written].iter().any(|p| {
                    std::ffi::CStr::from_bytes_until_nul(&p.extension_name).ok()
                        == Some(VK_OHOS_SURFACE_EXT_NAME)
                });
                return if found {
                    Ok(())
                } else {
                    Err("VK_OHOS_surface instance extension not advertised".to_owned())
                };
            }
            VK_INCOMPLETE => continue,
            other => {
                return Err(format!(
                    "vkEnumerateInstanceExtensionProperties(list) failed rc={other}"
                ));
            }
        }
    }
    Err("vkEnumerateInstanceExtensionProperties kept returning VK_INCOMPLETE".to_owned())
}

/// 经 `dlopen("libvulkan.so")` 与 `dlsym` 动态探测运行时是否具备 `VK_OHOS_surface` 能力。
///
/// 严禁对 `libvulkan.so` 使用 `#[link]`,以免无 Vulkan 驱动的设备因 `DT_NEEDED` 加载失败。
/// 探测结果通过进程级 [`OnceLock`] 缓存,并在返回前由 [`DlHandleGuard`] 释放句柄。
pub(crate) fn probe_vulkan_ohos_surface(native_window_ptr: u64) -> Result<(), FormaError> {
    if native_window_ptr == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "VK_OHOS_surface probe received null native_window handle".to_owned(),
        });
    }
    match VULKAN_OHOS_PROBE.get_or_init(run_vulkan_ohos_probe) {
        Ok(()) => Ok(()),
        Err(msg) => Err(FormaError::InvalidOperation {
            reason: msg.clone(),
        }),
    }
}

/// Reports whether the production `OH_Vulkan` `SceneDirect` swapchain backend is compiled and ready.
pub(crate) const fn vulkan_scene_direct_ready() -> bool {
    cfg!(all(
        target_os = "linux",
        target_env = "ohos",
        feature = "gpu"
    ))
}

#[cfg(all(target_os = "linux", target_env = "ohos", feature = "gpu"))]
type OhosGpuWindowEntry = (forma_render::gpu_window::GpuWindowBackend, (u16, u16));

#[cfg(all(target_os = "linux", target_env = "ohos", feature = "gpu"))]
fn ohos_gpu_backends() -> &'static Mutex<BTreeMap<usize, OhosGpuWindowEntry>> {
    static OHOS_GPU_BACKENDS: OnceLock<Mutex<BTreeMap<usize, OhosGpuWindowEntry>>> =
        OnceLock::new();
    OHOS_GPU_BACKENDS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Drops any cached `GpuWindowBackend` swapchain bound to `window` before the host destroys it.
pub(crate) fn evict_vulkan_window_backend(window: OpaqueWindowHandle) {
    #[cfg(all(target_os = "linux", target_env = "ohos", feature = "gpu"))]
    {
        let mut cache = ohos_gpu_backends()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _ = cache.remove(&window.addr());
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos", feature = "gpu")))]
    {
        let _ = window;
    }
}

/// Registers raw font bytes onto an already-cached OHOS `GpuWindowBackend`, if present.
pub(crate) fn register_vulkan_window_font(
    window: OpaqueWindowHandle,
    font_id: u64,
    bytes: &Arc<[u8]>,
) -> Result<(), FormaError> {
    #[cfg(all(target_os = "linux", target_env = "ohos", feature = "gpu"))]
    {
        let mut cache = ohos_gpu_backends()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((backend, _)) = cache.get_mut(&window.addr()) {
            backend.register_font_bytes(font_id, Arc::clone(bytes))?;
        }
        Ok(())
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos", feature = "gpu")))]
    {
        let _ = (window, font_id, bytes);
        Ok(())
    }
}

/// Attempts to present a `SceneDirect` frame over `OH_Vulkan` (`SPEC-V5-02-R2`, `SPEC-V6-03-R4`).
///
/// Re-checks [`probe_vulkan_ohos_surface`] first, then routes through a per-window cached
/// `forma_render::gpu_window::GpuWindowBackend` attached via `GpuSurfaceSource::OhosNativeWindow`.
/// Evicts the cache entry on any probe/surface/present failure so callers fall back cleanly to
/// `NativeWindowCpu`.
#[cfg(all(target_os = "linux", target_env = "ohos", feature = "gpu"))]
pub(crate) fn present_vulkan_scene_direct(
    window: OpaqueWindowHandle,
    scene: &forma_kernel::RecordedSceneFrame,
    decision: &forma_runtime::PresentDecision,
    viewport: (u32, u32),
    _scale_factor: f32,
    registered_fonts: &BTreeMap<u64, Arc<[u8]>>,
) -> Result<forma_runtime::PresentOutcome, FormaError> {
    use forma_render::gpu_window::{GpuSurfaceSource, GpuWindowBackend};
    use forma_runtime::{PresentDecision, PresentOutcome};

    let key = window.addr();
    if let Err(err) = probe_vulkan_ohos_surface(key as u64) {
        evict_vulkan_window_backend(window);
        return Err(err);
    }
    let width = match u16::try_from(viewport.0) {
        Ok(w) => w,
        Err(_) => {
            evict_vulkan_window_backend(window);
            return Err(FormaError::InvalidOperation {
                reason: format!("OHOS SceneDirect width exceeds u16::MAX: {}", viewport.0),
            });
        }
    };
    let height = match u16::try_from(viewport.1) {
        Ok(h) => h,
        Err(_) => {
            evict_vulkan_window_backend(window);
            return Err(FormaError::InvalidOperation {
                reason: format!("OHOS SceneDirect height exceeds u16::MAX: {}", viewport.1),
            });
        }
    };
    if width == 0 || height == 0 {
        evict_vulkan_window_backend(window);
        return Err(FormaError::InvalidOperation {
            reason: format!("OHOS SceneDirect viewport must be non-zero, got {width}x{height}"),
        });
    }
    if matches!(decision, PresentDecision::Skip) {
        return Ok(PresentOutcome::SkippedStatic);
    }

    let mut cache = ohos_gpu_backends()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !cache.contains_key(&key) {
        // SAFETY: `window` is an open, non-null `OHNativeWindow` kept alive until `close`/`Drop`
        // calls `evict_vulkan_window_backend(window)` to drop the cached `wgpu::Surface` first.
        let mut backend = unsafe {
            GpuWindowBackend::attach(
                GpuSurfaceSource::OhosNativeWindow {
                    native_window_ptr: key as u64,
                },
                width,
                height,
            )?
        };
        for (&font_id, bytes) in registered_fonts {
            // Non-fatal: skip any bad entry rather than dropping a healthy Vulkan swapchain.
            let _ = backend.register_font_bytes(font_id, Arc::clone(bytes));
        }
        cache.insert(key, (backend, (width, height)));
    }
    let res = match cache.get_mut(&key) {
        Some((backend, stored_size)) => {
            if *stored_size != (width, height) {
                backend.resize(width, height);
                *stored_size = (width, height);
            }
            let skipped_before = backend.skipped_present_count();
            match decision {
                PresentDecision::Skip => Ok(PresentOutcome::SkippedStatic),
                PresentDecision::Full => backend.present_frame(scene).map(|_| {
                    if backend.skipped_present_count() != skipped_before {
                        PresentOutcome::SkippedStatic
                    } else {
                        PresentOutcome::PresentedFull
                    }
                }),
                PresentDecision::Partial(rects) => {
                    if rects.is_empty() {
                        Ok(PresentOutcome::SkippedStatic)
                    } else {
                        backend.present_frame_damaged(scene, rects).map(|_| {
                            if backend.skipped_present_count() != skipped_before {
                                PresentOutcome::SkippedStatic
                            } else {
                                PresentOutcome::PresentedPartial {
                                    rects: u32::try_from(rects.len()).unwrap_or(u32::MAX),
                                }
                            }
                        })
                    }
                }
            }
        }
        None => Err(FormaError::CapabilityDenied {
            extension: "platform.harmonyos.vulkan".to_owned(),
            reason: "OHOS Vulkan swapchain cache entry missing after attach".to_owned(),
        }),
    };
    if res.is_err() {
        let _ = cache.remove(&key);
    }
    res
}

/// Attempts to present a `SceneDirect` frame over `OH_Vulkan` (`SPEC-V5-02-R2`, `SPEC-V6-03-R4`).
///
/// Re-checks [`probe_vulkan_ohos_surface`] first. On non-OHOS targets or builds without
/// `feature = "gpu"`, honestly returns [`FormaError::CapabilityDenied`] so callers fall back
/// to `NativeWindowCpu` (`PENDING-HARDWARE-OHOS`).
#[cfg(not(all(target_os = "linux", target_env = "ohos", feature = "gpu")))]
pub(crate) fn present_vulkan_scene_direct(
    window: OpaqueWindowHandle,
    _scene: &forma_kernel::RecordedSceneFrame,
    _decision: &forma_runtime::PresentDecision,
    _viewport: (u32, u32),
    _scale_factor: f32,
    _registered_fonts: &BTreeMap<u64, Arc<[u8]>>,
) -> Result<forma_runtime::PresentOutcome, FormaError> {
    probe_vulkan_ohos_surface(window.addr() as u64)?;
    Err(FormaError::CapabilityDenied {
        extension: "platform.harmonyos.vulkan".to_owned(),
        reason: "OH_Vulkan VK_OHOS_surface probed ok, but forma-platform gpu feature is disabled (or non-OHOS target); falling back to NativeWindowCpu (PENDING-HARDWARE-OHOS)".to_owned(),
    })
}

/// 从 `OH_ArkUI_SurfaceHolder` 查询底层 `OHNativeWindow` 并转为安全不透明句柄。
///
/// # Safety
/// 调用方须保证 `holder` 指向有效且存活的 `ArkUISurfaceHolder`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
// SAFETY: caller guarantees `holder` points to a live `ArkUISurfaceHolder` (null returns `None`).
pub unsafe fn surface_holder_native_window(
    holder: *mut ArkUISurfaceHolder,
) -> Option<OpaqueWindowHandle> {
    if holder.is_null() {
        return None;
    }
    // SAFETY: 调用方保证 `holder` 有效;返回空指针时 `window_handle_from_raw` 返回 `None`。
    let raw = unsafe { OH_ArkUI_XComponent_GetNativeWindow(holder) };
    // SAFETY: 透传有效性契约至 `window_handle_from_raw`。
    unsafe { window_handle_from_raw(raw) }
}

// ---------------------------------------------------------------------------
// OH_InputMethod & OH_ArkUI_AccessibilityProvider (SPEC-V3-03-R2)
// ---------------------------------------------------------------------------

/// `OH_InputMethod` 控制器不透明句柄。
pub type InputMethodProxy = c_void;
/// `InputMethod_CursorInfo` 不透明句柄(由 `OH_CursorInfo_Create` 分配,`OH_CursorInfo_Destroy` 释放)。
pub type InputMethodCursorInfo = c_void;
/// `ArkUI_AccessibilityElementInfo` 不透明句柄。
pub type ArkUIAccessibilityElementInfo = c_void;

/// OHOS `ArkUI_AccessibleRect` 无障碍矩形 ABI 结构(单位:物理 `px`)。
#[repr(C)]
pub struct ArkUIA11yRect {
    /// 左 X(px)。
    pub left_top_x: i32,
    /// 顶 Y(px)。
    pub left_top_y: i32,
    /// 右下 X(px)。
    pub right_bottom_x: i32,
    /// 右下 Y(px)。
    pub right_bottom_y: i32,
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
struct CursorInfoGuard(*mut InputMethodCursorInfo);

#[cfg(all(target_os = "linux", target_env = "ohos"))]
impl CursorInfoGuard {
    fn new(rect: &ImeCursorRect) -> Result<Self, FormaError> {
        // SAFETY: `OH_CursorInfo_Create` accepts plain `f64` values and returns NULL on failure.
        let ptr = unsafe {
            OH_CursorInfo_Create(
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            )
        };
        if ptr.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "OH_CursorInfo_Create 返回空指针".to_owned(),
            });
        }
        Ok(Self(ptr))
    }
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
impl Drop for CursorInfoGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` came from `OH_CursorInfo_Create` and is uniquely owned here.
            unsafe { OH_CursorInfo_Destroy(self.0) };
            self.0 = ptr::null_mut();
        }
    }
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
#[link(name = "ohinputmethod")]
unsafe extern "C" {
    /// 创建不透明 `InputMethod_CursorInfo` 实例(对齐 `inputmethod_cursor_info_capi.h`)。
    pub fn OH_CursorInfo_Create(
        left: f64,
        top: f64,
        width: f64,
        height: f64,
    ) -> *mut InputMethodCursorInfo;
    /// 销毁 `InputMethod_CursorInfo` 实例。
    pub fn OH_CursorInfo_Destroy(cursor_info: *mut InputMethodCursorInfo);
    /// 上报最新光标位置以驱动候选窗定位(对齐 `inputmethod_inputmethod_proxy_capi.h`)。
    pub fn OH_InputMethodProxy_NotifyCursorUpdate(
        proxy: *mut InputMethodProxy,
        cursor_info: *mut InputMethodCursorInfo,
    ) -> i32;
}

#[cfg(all(target_os = "linux", target_env = "ohos"))]
#[link(name = "ace_ndk.z")]
unsafe extern "C" {
    /// 设置无障碍元素唯一 ID(对齐 `native_interface_accessibility.h` 的 `int32_t`)。
    pub fn OH_ArkUI_AccessibilityElementInfoSetElementId(
        element: *mut ArkUIAccessibilityElementInfo,
        element_id: i32,
    ) -> i32;
    /// 设置无障碍元素组件类型字符串。
    pub fn OH_ArkUI_AccessibilityElementInfoSetComponentType(
        element: *mut ArkUIAccessibilityElementInfo,
        component_type: *const c_char,
    ) -> i32;
    /// 设置无障碍文本名称。
    pub fn OH_ArkUI_AccessibilityElementInfoSetAccessibilityText(
        element: *mut ArkUIAccessibilityElementInfo,
        text: *const c_char,
    ) -> i32;
    /// 设置焦点态。
    pub fn OH_ArkUI_AccessibilityElementInfoSetFocused(
        element: *mut ArkUIAccessibilityElementInfo,
        focused: bool,
    ) -> i32;
    /// 设置启用态。
    pub fn OH_ArkUI_AccessibilityElementInfoSetEnabled(
        element: *mut ArkUIAccessibilityElementInfo,
        enabled: bool,
    ) -> i32;
    /// 设置屏幕空间矩形(物理 `px`)。
    pub fn OH_ArkUI_AccessibilityElementInfoSetScreenRect(
        element: *mut ArkUIAccessibilityElementInfo,
        rect: *mut ArkUIA11yRect,
    ) -> i32;
}

/// 将安全 [`ImeCursorRect`] 经 `OH_CursorInfo_Create` 同步给 `OH_InputMethodProxy`。
///
/// # Safety
/// 调用方须保证 `proxy` 指向有效的 `InputMethodProxy`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
// SAFETY: caller guarantees `proxy` points to a live `InputMethodProxy` (null returns `Err`).
pub unsafe fn notify_ime_cursor_update(
    proxy: *mut InputMethodProxy,
    rect: &ImeCursorRect,
) -> Result<(), FormaError> {
    if proxy.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "InputMethodProxy 为空指针".to_owned(),
        });
    }
    rect.validate()?;
    let guard = CursorInfoGuard::new(rect)?;
    // SAFETY: `proxy` 非空且由调用方保活,`guard.0` 由 `OH_CursorInfo_Create` 分配并在作用域结束时销毁。
    let rc = unsafe { OH_InputMethodProxy_NotifyCursorUpdate(proxy, guard.0) };
    if rc != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("OH_InputMethodProxy_NotifyCursorUpdate 失败({rc})"),
        });
    }
    Ok(())
}

/// 将纯安全 [`OhosA11yElement`] 写入 `ArkUI_AccessibilityElementInfo`(按 `scale_factor = 1.0`)。
///
/// # Safety
/// 调用方须保证 `target` 指向有效的 `ArkUIAccessibilityElementInfo`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
// SAFETY: caller guarantees `target` points to a live `ArkUIAccessibilityElementInfo`.
pub unsafe fn write_ohos_a11y_element(
    target: *mut ArkUIAccessibilityElementInfo,
    el: &OhosA11yElement,
) -> Result<(), FormaError> {
    // SAFETY: 透传调用方的 `target` 有效性契约。
    unsafe { write_ohos_a11y_element_scaled(target, el, 1.0) }
}

/// 将纯安全 [`OhosA11yElement`] 写入 `ArkUI_AccessibilityElementInfo`,并按 `scale_factor`
/// 将逻辑 dp 矩形换算为物理 `px`。
///
/// # Safety
/// 调用方须保证 `target` 指向有效的 `ArkUIAccessibilityElementInfo`。
#[cfg(all(target_os = "linux", target_env = "ohos"))]
// SAFETY: caller guarantees `target` points to a live `ArkUIAccessibilityElementInfo` (null returns `Err`).
pub unsafe fn write_ohos_a11y_element_scaled(
    target: *mut ArkUIAccessibilityElementInfo,
    el: &OhosA11yElement,
    scale_factor: f32,
) -> Result<(), FormaError> {
    if target.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "ArkUIAccessibilityElementInfo 为空指针".to_owned(),
        });
    }
    let element_id = packed_element_id_to_i32(el.element_id)?;
    let scaled_rect = el
        .rect
        .map(|raw| scale_a11y_rect_to_px(raw, scale_factor))
        .transpose()?;
    if el.rect.is_none() && (!scale_factor.is_finite() || scale_factor <= 0.0) {
        return Err(FormaError::InvalidOperation {
            reason: format!("OHOS 无障碍 scale_factor 非法({scale_factor}),必须为正有限数"),
        });
    }
    let comp =
        CString::new(el.component_type.as_str()).map_err(|_| FormaError::InvalidOperation {
            reason: "无障碍组件类型含 NUL 字节".to_owned(),
        })?;
    let text = CString::new(el.text.as_str()).map_err(|_| FormaError::InvalidOperation {
        reason: "无障碍文本含 NUL 字节".to_owned(),
    })?;
    let check_rc = |name: &str, rc: i32| -> Result<(), FormaError> {
        if rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("{name} 失败({rc})"),
            });
        }
        Ok(())
    };
    // SAFETY: `target` 由调用方保活,`comp`/`text` 在函数作用域内有效,`element_id` 已校验为非负 `i32`。
    check_rc("OH_ArkUI_AccessibilityElementInfoSetElementId", unsafe {
        OH_ArkUI_AccessibilityElementInfoSetElementId(target, element_id)
    })?;
    // SAFETY: `target` is non-null and caller-kept-alive; `comp` is a NUL-terminated `CString`
    // living across this synchronous call.
    check_rc(
        "OH_ArkUI_AccessibilityElementInfoSetComponentType",
        unsafe { OH_ArkUI_AccessibilityElementInfoSetComponentType(target, comp.as_ptr()) },
    )?;
    // SAFETY: `target` is non-null and caller-kept-alive; `text` is a NUL-terminated `CString`
    // living across this synchronous call.
    check_rc(
        "OH_ArkUI_AccessibilityElementInfoSetAccessibilityText",
        unsafe { OH_ArkUI_AccessibilityElementInfoSetAccessibilityText(target, text.as_ptr()) },
    )?;
    // SAFETY: `target` is non-null and caller-kept-alive for `write_ohos_a11y_element_scaled`;
    // `el.focused` is a plain `bool`.
    check_rc("OH_ArkUI_AccessibilityElementInfoSetFocused", unsafe {
        OH_ArkUI_AccessibilityElementInfoSetFocused(target, el.focused)
    })?;
    // SAFETY: `target` is non-null and caller-kept-alive for `write_ohos_a11y_element_scaled`;
    // `el.enabled` is a plain `bool`.
    check_rc("OH_ArkUI_AccessibilityElementInfoSetEnabled", unsafe {
        OH_ArkUI_AccessibilityElementInfoSetEnabled(target, el.enabled)
    })?;
    if let Some([left_top_x, left_top_y, right_bottom_x, right_bottom_y]) = scaled_rect {
        let mut rect = ArkUIA11yRect {
            left_top_x,
            left_top_y,
            right_bottom_x,
            right_bottom_y,
        };
        // SAFETY: `target` is non-null and caller-kept-alive; `rect` is an initialized stack
        // `ArkUIA11yRect` borrowed mutably only for this synchronous call.
        check_rc("OH_ArkUI_AccessibilityElementInfoSetScreenRect", unsafe {
            OH_ArkUI_AccessibilityElementInfoSetScreenRect(target, &mut rect)
        })?;
    }
    Ok(())
}

/// 从 CAPI 反向无障碍动作回调构造安全 [`OhosA11yInput`]。
pub(crate) fn dispatch_a11y_action_from_capi(
    element_id: i64,
    action_code: u32,
    text_arg: Option<String>,
) -> Result<OhosA11yInput, FormaError> {
    map_ohos_a11y_action(element_id as u64, action_code, text_arg)
}

/// 等待同步栅栏 `fence_fd` 可读并在所有退出路径关闭它。
pub(crate) fn wait_and_close_fence(fence_fd: i32, timeout_ms: i32) -> Result<(), FormaError> {
    if fence_fd < 0 {
        return Ok(());
    }
    let wait_res = wait_fence_fd(fence_fd, timeout_ms);
    // 无论成功、超时还是报错,都关闭 fence_fd 避免 fd 泄漏。
    // SAFETY: `fence_fd >= 0` 由 `RequestBuffer` 交出并归本函数独占关闭一次。
    unsafe {
        let _ = close(fence_fd);
    }
    wait_res
}

fn wait_fence_fd(fence_fd: i32, timeout_ms: i32) -> Result<(), FormaError> {
    // Preserve negative timeouts as POSIX infinite wait (`poll(..., -1)`).
    let deadline =
        (timeout_ms >= 0).then(|| Instant::now() + Duration::from_millis(timeout_ms as u64));
    let mut pfd = PollFd {
        fd: fence_fd,
        events: POLLIN,
        revents: 0,
    };
    loop {
        let wait_ms = match deadline {
            None => -1,
            Some(dl) => {
                let remaining = dl.saturating_duration_since(Instant::now());
                i32::try_from(remaining.as_millis()).unwrap_or(i32::MAX)
            }
        };
        pfd.revents = 0;
        // SAFETY: `pfd` 为栈上有效 `PollFd`,数量恒为 1。
        let rc = unsafe { poll(&mut pfd, 1, wait_ms) };
        if rc > 0 {
            if (pfd.revents & POLLIN) != 0 {
                return Ok(());
            }
            return Err(FormaError::InvalidOperation {
                reason: format!("fence_fd 等待异常(revents={:#x})", pfd.revents),
            });
        }
        if rc == 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("fence_fd 等待超时({timeout_ms}ms)"),
            });
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(EINTR) {
            if deadline.is_none_or(|dl| Instant::now() < dl) {
                continue;
            }
            return Err(FormaError::InvalidOperation {
                reason: format!("fence_fd 等待超时({timeout_ms}ms)"),
            });
        }
        return Err(FormaError::InvalidOperation {
            reason: format!("fence_fd poll 失败({err})"),
        });
    }
}

// ---------------------------------------------------------------------------
// OH_NativeVSync (SPEC-V4-01-R4)
// ---------------------------------------------------------------------------

/// `OH_NativeVSync` 不透明句柄。
pub type OHNativeVSync = c_void;
/// `OH_NativeVSync_RequestFrame` 单次回调签名。
pub type OHNativeVSyncFrameCallback =
    Option<unsafe extern "C" fn(timestamp: i64, data: *mut c_void)>;

#[link(name = "native_vsync")]
unsafe extern "C" {
    /// 创建 `OH_NativeVSync` 实例（`length` 为不含 NUL 的字节长度）。
    pub fn OH_NativeVSync_Create(name: *const c_char, length: u32) -> *mut OHNativeVSync;
    /// 销毁 `OH_NativeVSync` 实例。
    pub fn OH_NativeVSync_Destroy(native_vsync: *mut OHNativeVSync);
    /// 请求下一次 VSync 单次回调。
    pub fn OH_NativeVSync_RequestFrame(
        native_vsync: *mut OHNativeVSync,
        callback: OHNativeVSyncFrameCallback,
        data: *mut c_void,
    ) -> c_int;
    /// 查询标称 VSync 刷新周期（纳秒）。
    pub fn OH_NativeVSync_GetPeriod(native_vsync: *mut OHNativeVSync, period: *mut i64) -> c_int;
}

struct OwnedOhosVsync {
    ptr: *mut OHNativeVSync,
    pending_tick_ns: Arc<AtomicU64>,
}

// SAFETY: `OwnedOhosVsync` holds unique ownership of `ptr`, only accessed while holding
// `OHOS_VSYNCS` mutex and destroyed only after removal and dropping the mutex guard.
// `pending_tick_ns` is an `Arc<AtomicU64>`.
unsafe impl Send for OwnedOhosVsync {}

static OHOS_VSYNCS: OnceLock<Mutex<BTreeMap<u64, OwnedOhosVsync>>> = OnceLock::new();
static NEXT_OHOS_VSYNC_ID: AtomicU64 = AtomicU64::new(1);

fn ohos_vsyncs() -> &'static Mutex<BTreeMap<u64, OwnedOhosVsync>> {
    OHOS_VSYNCS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

unsafe extern "C" fn ohos_vsync_callback(timestamp: i64, data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: Each successful `OH_NativeVSync_RequestFrame` transfers one cloned
    // `Arc<AtomicU64>` ownership into `data` for this single one-shot callback invocation.
    let slot = unsafe { Arc::from_raw(data.cast::<AtomicU64>()) };
    // Non-positive timestamps use OHOS_INVALID_TICK_SENTINEL (u64::MAX), strictly disjoint
    // from 0 (empty) and 1..=i64::MAX (valid monotonic ns).
    let encoded = if timestamp > 0 {
        timestamp as u64
    } else {
        OHOS_INVALID_TICK_SENTINEL
    };
    slot.store(encoded, Ordering::Release);
}

fn ohos_vsync_create() -> u64 {
    let name = c"forma_vsync";
    // SAFETY: `name` is a valid NUL-terminated static C string and `11` is its exact byte length
    // excluding NUL.
    let ptr = unsafe { OH_NativeVSync_Create(name.as_ptr(), 11) };
    if ptr.is_null() {
        return 0;
    }
    let id = NEXT_OHOS_VSYNC_ID.fetch_add(1, Ordering::Relaxed);
    let owned = OwnedOhosVsync {
        ptr,
        pending_tick_ns: Arc::new(AtomicU64::new(0)),
    };
    let mut table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
    table.insert(id, owned);
    id
}

fn ohos_vsync_destroy(handle: u64) {
    let removed = {
        let mut table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
        table.remove(&handle)
    };
    if let Some(owned) = removed {
        // SAFETY: `owned` has been removed from `OHOS_VSYNCS` and the mutex guard is already
        // dropped; `owned.ptr` is uniquely owned here. If OpenHarmony drops a pending callback
        // during destroy without invoking it, that single `Arc<AtomicU64>` leaks once rather
        // than risking a UAF.
        unsafe { OH_NativeVSync_Destroy(owned.ptr) };
    }
}

fn ohos_vsync_get_period_ns(handle: u64) -> Option<u64> {
    let table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
    let owned = table.get(&handle)?;
    let mut period: i64 = 0;
    // SAFETY: `owned.ptr` is live while `table` mutex is held and `period` is a valid stack out-param.
    let rc = unsafe { OH_NativeVSync_GetPeriod(owned.ptr, &mut period) };
    (rc == 0 && period > 0).then_some(period as u64)
}

fn ohos_vsync_request_frame(handle: u64) -> i32 {
    // Keep `OHOS_VSYNCS` locked across async callback registration so a concurrent destroy
    // cannot free `owned.ptr` mid-call.
    let table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(owned) = table.get(&handle) else {
        return -1;
    };
    let data = Arc::into_raw(Arc::clone(&owned.pending_tick_ns))
        .cast_mut()
        .cast::<c_void>();
    // SAFETY: `owned.ptr` is live while `table` mutex is held, `ohos_vsync_callback` matches
    // `OHNativeVSyncFrameCallback`, and ownership of `data` transfers to the callback on `rc == 0`.
    let rc = unsafe { OH_NativeVSync_RequestFrame(owned.ptr, Some(ohos_vsync_callback), data) };
    if rc != 0 {
        // SAFETY: Registration failed, so the callback will never run; reclaim the cloned Arc.
        drop(unsafe { Arc::from_raw(data.cast::<AtomicU64>()) });
    }
    rc
}

fn ohos_vsync_take_frame_ns(handle: u64) -> Option<u64> {
    let slot = {
        let table = ohos_vsyncs().lock().unwrap_or_else(PoisonError::into_inner);
        table.get(&handle).map(|o| Arc::clone(&o.pending_tick_ns))
    }?;
    let raw = slot.swap(0, Ordering::AcqRel);
    (raw != 0).then_some(raw)
}

/// 构造绑定真实 `OH_NativeVSync` CAPI 的 [`OhosVsyncFfi`] 函数表。
pub(crate) fn native_vsync_ffi() -> OhosVsyncFfi {
    OhosVsyncFfi {
        create: ohos_vsync_create,
        destroy: ohos_vsync_destroy,
        get_period_ns: ohos_vsync_get_period_ns,
        request_frame: ohos_vsync_request_frame,
        take_frame_ns: ohos_vsync_take_frame_ns,
        now_ns: crate::monotonic_now_ns,
    }
}

/// 在 OHOS AppSpawn (`normal_hap`) 进程内运行单条 `harmonyos::ffi` 自检用例。
///
/// 仅在非默认 feature `ohos-selftest` 下导出;返回 `1` = 通过、`0` = 失败、
/// `-1` = 索引越界、`-2` = 捕获到 panic(供 `scripts/test-ohos-hap.sh` 经 `dlopen`
/// 在 SELinux 禁止 `execve` 的沙箱内实测 FFI 守卫)。
#[cfg(all(target_os = "linux", target_env = "ohos", feature = "ohos-selftest"))]
#[unsafe(no_mangle)]
pub extern "C" fn forma_ohos_run_ffi_selftest(index: u32) -> i32 {
    std::panic::catch_unwind(|| {
        let res = match index {
            0 => selftest_wait_and_close_fence_negative_fd(),
            1 => selftest_wait_fence_fd_negative_fd_times_out(),
            2 => selftest_null_handle_guards(),
            3 => selftest_dispatch_a11y_action_guards(),
            4 => selftest_stride_and_buffer_validation(),
            _ => return -1,
        };
        i32::from(res.is_ok())
    })
    .unwrap_or(-2)
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_wait_and_close_fence_negative_fd() -> Result<(), &'static str> {
    if wait_and_close_fence(-1, 0).is_err() {
        return Err("wait_and_close_fence(-1, 0) returned Err");
    }
    if wait_and_close_fence(-42, -1).is_err() {
        return Err("wait_and_close_fence(-42, -1) returned Err");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_wait_fence_fd_negative_fd_times_out() -> Result<(), &'static str> {
    let Err(err) = wait_fence_fd(-1, 1) else {
        return Err("wait_fence_fd(-1, 1) unexpectedly succeeded");
    };
    if !matches!(err, FormaError::InvalidOperation { .. }) {
        return Err("wait_fence_fd(-1, 1) returned wrong error variant");
    }
    if !err.to_string().contains("超时") {
        return Err("wait_fence_fd(-1, 1) error message missing timeout text");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_null_handle_guards() -> Result<(), &'static str> {
    let rect =
        ImeCursorRect::new(0.0, 0.0, 2.0, 16.0).map_err(|_| "valid ImeCursorRect rejected")?;
    let el = OhosA11yElement {
        element_id: 1u64 << 32,
        role: 0,
        component_type: "Button".to_owned(),
        text: "ok".to_owned(),
        states: 0,
        focused: false,
        enabled: true,
        checked: false,
        expanded: false,
        selected: false,
        required: false,
        readonly: false,
        multiselectable: false,
        invalid: false,
        busy: false,
        pressed: false,
        indeterminate: false,
        has_popup: false,
        modal: false,
        rect: Some([10.0, 20.0, 100.0, 40.0]),
        live_region: forma_kernel::LiveRegion::Off,
        relations: Vec::new(),
        agent_actions: Vec::new(),
    };
    // SAFETY: Passing null explicitly verifies the null-pointer rejection guards.
    let (win_res, sh_res, ime_res, a11y_res, a11y_scaled_res) = unsafe {
        (
            window_handle_from_raw(ptr::null_mut()),
            surface_holder_native_window(ptr::null_mut()),
            notify_ime_cursor_update(ptr::null_mut(), &rect),
            write_ohos_a11y_element(ptr::null_mut(), &el),
            write_ohos_a11y_element_scaled(ptr::null_mut(), &el, 3.0),
        )
    };
    if win_res.is_some() || sh_res.is_some() {
        return Err("null handle unexpectedly returned Some");
    }
    if !matches!(ime_res, Err(FormaError::InvalidOperation { .. }))
        || !matches!(a11y_res, Err(FormaError::InvalidOperation { .. }))
        || !matches!(a11y_scaled_res, Err(FormaError::InvalidOperation { .. }))
    {
        return Err("null IME/a11y guard did not return InvalidOperation");
    }
    let null_probe = probe_vulkan_ohos_surface(0);
    if !matches!(null_probe, Err(FormaError::InvalidOperation { .. })) {
        return Err("null native_window probe did not return InvalidOperation");
    }
    let live_probe = probe_vulkan_ohos_surface(0x1000);
    if !matches!(
        live_probe,
        Ok(()) | Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("live native_window probe returned unexpected error kind");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_dispatch_a11y_action_guards() -> Result<(), &'static str> {
    use crate::harmonyos::ime_a11y::{OhosSemanticAction, a11y_action_code};

    let mapped = dispatch_a11y_action_from_capi(9, a11y_action_code::CLICK, None)
        .map_err(|_| "CLICK mapping failed")?;
    if a11y_action_code::CLICK != 0x10
        || a11y_action_code::SET_TEXT != 0x4000
        || mapped.node_id != 9
        || mapped.action != OhosSemanticAction::Press
    {
        return Err("CLICK mapping mismatch");
    }
    if !matches!(
        dispatch_a11y_action_from_capi(9, 0x01, None),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("legacy CLICK code 0x01 not rejected");
    }
    if packed_element_id_to_i32((9u64 << 32) | 1).ok() != Some(9)
        || packed_element_id_to_i32(((i32::MAX as u64 + 1) << 32) | 1).is_ok()
    {
        return Err("packed_element_id_to_i32 guard mismatch");
    }
    if scale_a11y_rect_to_px([10.0, 20.0, 100.0, 40.0], 3.0).ok() != Some([30, 60, 330, 180])
        || scale_a11y_rect_to_px([10.0, 20.0, 100.0, 40.0], 0.0).is_ok()
    {
        return Err("scale_a11y_rect_to_px guard mismatch");
    }
    if !matches!(
        dispatch_a11y_action_from_capi(9, a11y_action_code::SET_TEXT, None),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("SET_TEXT without text not rejected");
    }
    if !matches!(
        dispatch_a11y_action_from_capi(9, 0xDEAD, None),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("unknown a11y action code not rejected");
    }
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    target_env = "ohos",
    any(test, feature = "ohos-selftest")
))]
fn selftest_stride_and_buffer_validation() -> Result<(), &'static str> {
    copy_rgba_rows_by_stride(&[], 0, 0, &mut [], 0).map_err(|_| "zero-sized copy failed")?;

    let src = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    let mut unaligned_dst = vec![0xCCu8; 20];
    copy_rgba_rows_by_stride(&src, 2, 2, &mut unaligned_dst, 10)
        .map_err(|_| "unaligned stride copy failed")?;
    if unaligned_dst[0..8] != src[0..8]
        || unaligned_dst[8..10] != [0xCC, 0xCC]
        || unaligned_dst[10..18] != src[8..16]
        || unaligned_dst[18..20] != [0xCC, 0xCC]
    {
        return Err("unaligned stride copy corrupted bytes");
    }

    let mut aligned_dst = vec![0x55u8; 128];
    copy_rgba_rows_by_stride(&src, 2, 2, &mut aligned_dst, 64)
        .map_err(|_| "64-byte aligned stride copy failed")?;
    if aligned_dst[0..8] != src[0..8]
        || aligned_dst[64..72] != src[8..16]
        || aligned_dst[63] != 0x55
    {
        return Err("64-byte aligned stride copy corrupted bytes");
    }

    if !matches!(
        copy_rgba_rows_by_stride(&src, u32::MAX, 1, &mut aligned_dst, 64),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src, 2, u32::MAX, &mut aligned_dst, 64),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src, 2, 2, &mut unaligned_dst, 7),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src[..15], 2, 2, &mut unaligned_dst, 10),
        Err(FormaError::InvalidOperation { .. })
    ) || !matches!(
        copy_rgba_rows_by_stride(&src, 2, 2, &mut unaligned_dst[..19], 10),
        Err(FormaError::InvalidOperation { .. })
    ) {
        return Err("invalid stride/buffer case was not rejected");
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux", target_env = "ohos"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn wait_and_close_fence_negative_fd_is_immediate_noop() {
        assert_eq!(selftest_wait_and_close_fence_negative_fd(), Ok(()));
    }

    #[test]
    fn wait_fence_fd_negative_fd_times_out_without_blocking() {
        assert_eq!(selftest_wait_fence_fd_negative_fd_times_out(), Ok(()));
    }

    #[test]
    fn null_handle_guards_reject_null_pointers_with_error() {
        assert_eq!(selftest_null_handle_guards(), Ok(()));
    }

    #[test]
    fn dispatch_a11y_action_rejects_unknown_code_and_missing_text() {
        assert_eq!(selftest_dispatch_a11y_action_guards(), Ok(()));
    }

    #[test]
    fn stride_and_buffer_dimension_validation_handles_alignment_edge_cases() {
        assert_eq!(selftest_stride_and_buffer_validation(), Ok(()));
    }
}

// ============================================================================
// PC 2in1 懒加载绑定（ADR-008/018：`unsafe` 集中于 ffi.rs，`pc_ffi.rs` 保持全安全）。
// 严禁对 libnative_window_manager.so / libudmf.so 使用 #[link]，以免 COMPAT_API=12
// 在 API 12-14 移动端因 DT_NEEDED 缺失而导致 dlopen 失败。
// ============================================================================

const RTLD_LAZY: c_int = 1; // verified in sysroot dlfcn.h:12
const RTLD_NOLOAD: c_int = 4; // verified in sysroot dlfcn.h:14
const RTLD_DEFAULT: *mut c_void = ptr::null_mut(); // verified in sysroot dlfcn.h:20

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

/// # Safety
/// Caller guarantees `handle` is either a valid `dlopen` handle or `RTLD_DEFAULT` (null),
/// and `name` is a NUL-terminated symbol name.
// SAFETY: caller guarantees `handle` is a valid `dlopen` handle or `RTLD_DEFAULT` and `name` is NUL-terminated.
unsafe fn load_sym<T: Copy>(handle: *mut c_void, name: &std::ffi::CStr) -> Option<T> {
    if std::mem::size_of::<T>() != std::mem::size_of::<*mut c_void>() {
        return None;
    }
    // SAFETY: 调用方保证 `handle` 为有效 `dlopen` 句柄且 `name` 为以 NUL 结尾的符号名。
    let sym = unsafe { dlsym(handle, name.as_ptr()) };
    if sym.is_null() {
        return None;
    }
    // SAFETY: 已校验 `size_of::<T>() == size_of::<*mut c_void>()`；aarch64-linux-ohos
    // 上数据指针与 C 函数指针位宽和对齐一致，`sym` 为非空符号地址。
    let func = unsafe { std::mem::transmute_copy::<*mut c_void, T>(&sym) };
    Some(func)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WindowManagerRect {
    pos_x: i32,
    pos_y: i32,
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WindowManagerWindowProperties {
    window_rect: WindowManagerRect,
    drawable_rect: WindowManagerRect,
    window_type: i32,
    is_full_screen: bool,
    is_layout_full_screen: bool,
    focusable: bool,
    touchable: bool,
    brightness: f32,
    is_keep_screen_on: bool,
    is_privacy_mode: bool,
    is_transparent: bool,
    id: u32,
    display_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WindowManagerAvoidArea {
    top_rect: WindowManagerRect,
    left_rect: WindowManagerRect,
    right_rect: WindowManagerRect,
    bottom_rect: WindowManagerRect,
}

const _: () = {
    assert!(std::mem::size_of::<WindowManagerRect>() == 16);
    assert!(std::mem::size_of::<WindowManagerAvoidArea>() == 64);
    assert!(std::mem::size_of::<WindowManagerWindowProperties>() == 56);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, window_rect) == 0);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, drawable_rect) == 16);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, window_type) == 32);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, is_full_screen) == 36);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, is_layout_full_screen) == 37);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, focusable) == 38);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, touchable) == 39);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, brightness) == 40);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, is_keep_screen_on) == 44);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, is_privacy_mode) == 45);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, is_transparent) == 46);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, id) == 48);
    assert!(std::mem::offset_of!(WindowManagerWindowProperties, display_id) == 52);
};

#[derive(Clone, Copy)]
struct WindowManagerApi {
    get_window_properties: unsafe extern "C" fn(i32, *mut WindowManagerWindowProperties) -> i32,
    get_window_avoid_area: unsafe extern "C" fn(i32, i32, *mut WindowManagerAvoidArea) -> i32,
}

static WINDOW_MANAGER_API: OnceLock<Option<WindowManagerApi>> = OnceLock::new();

fn window_manager_api() -> Result<&'static WindowManagerApi, FormaError> {
    let cached = WINDOW_MANAGER_API.get_or_init(|| {
        // SAFETY: 静态 NUL 结尾共享库名与有效 `RTLD_LAZY` 标志。
        let handle = unsafe { dlopen(c"libnative_window_manager.so".as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` 非空且来自 `dlopen`。
        let get_window_properties =
            unsafe { load_sym(handle, c"OH_WindowManager_GetWindowProperties") };
        // SAFETY: `handle` 非空且来自 `dlopen`。
        let get_window_avoid_area =
            unsafe { load_sym(handle, c"OH_WindowManager_GetWindowAvoidArea") };
        if let (Some(get_window_properties), Some(get_window_avoid_area)) =
            (get_window_properties, get_window_avoid_area)
        {
            // 故意保持 handle 在进程生命周期内打开，使已解析的函数指针持续有效。
            Some(WindowManagerApi {
                get_window_properties,
                get_window_avoid_area,
            })
        } else {
            // SAFETY: 任一符号缺失时立即关闭未缓存的 handle，避免句柄泄漏。
            unsafe {
                let _ = dlclose(handle);
            }
            None
        }
    });
    cached.as_ref().ok_or_else(|| {
        forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_WINDOW_MANAGER_EXT,
            "libnative_window_manager.so unavailable (requires API 15+)",
        )
    })
}

pub(crate) fn pc_query_window_properties(
    window_id: i32,
) -> Result<crate::harmonyos::pc_ffi::OhosWindowProperties, FormaError> {
    if window_id <= 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("window_id 非法({window_id})"),
        });
    }
    let api = window_manager_api()?;
    let mut raw = WindowManagerWindowProperties::default();
    // SAFETY: `raw` 为栈上有效可写 `WindowManagerWindowProperties`，布局已由编译期断言校验。
    let rc = unsafe { (api.get_window_properties)(window_id, &mut raw) };
    if rc != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("OH_WindowManager_GetWindowProperties 失败 rc={rc}"),
        });
    }
    Ok(crate::harmonyos::pc_ffi::OhosWindowProperties {
        window_rect: crate::harmonyos::pc_ffi::OhosWindowRect {
            pos_x: raw.window_rect.pos_x,
            pos_y: raw.window_rect.pos_y,
            width: raw.window_rect.width,
            height: raw.window_rect.height,
        },
        drawable_rect: crate::harmonyos::pc_ffi::OhosWindowRect {
            pos_x: raw.drawable_rect.pos_x,
            pos_y: raw.drawable_rect.pos_y,
            width: raw.drawable_rect.width,
            height: raw.drawable_rect.height,
        },
        window_type: raw.window_type,
        is_fullscreen: raw.is_full_screen,
        is_layout_fullscreen: raw.is_layout_full_screen,
        focusable: raw.focusable,
        touchable: raw.touchable,
        window_id: raw.id,
        display_id: raw.display_id,
    })
}

pub(crate) fn pc_query_window_avoid_area(
    window_id: i32,
    area_type: i32,
) -> Result<crate::harmonyos::stage::HarmonySafeInsets, FormaError> {
    if window_id <= 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("window_id 非法({window_id})"),
        });
    }
    if !(0..=4).contains(&area_type) {
        return Err(FormaError::InvalidOperation {
            reason: format!("avoid area_type 非法({area_type})，期望 0..=4"),
        });
    }
    let api = window_manager_api()?;
    let mut raw = WindowManagerAvoidArea::default();
    // SAFETY: `raw` 为栈上有效可写 `WindowManagerAvoidArea`，布局已由编译期断言校验。
    let rc = unsafe { (api.get_window_avoid_area)(window_id, area_type, &mut raw) };
    if rc != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("OH_WindowManager_GetWindowAvoidArea 失败 rc={rc}"),
        });
    }
    Ok(crate::harmonyos::stage::HarmonySafeInsets {
        top: raw.top_rect.height as f32,
        right: raw.right_rect.width as f32,
        bottom: raw.bottom_rect.height as f32,
        left: raw.left_rect.width as f32,
    })
}

#[repr(C)]
struct OHUdmfData {
    _private: [u8; 0],
}

#[repr(C)]
struct OHUdmfRecord {
    _private: [u8; 0],
}

#[repr(C)]
struct OHUdsPlainText {
    _private: [u8; 0],
}

#[repr(C)]
struct OHUdsHtml {
    _private: [u8; 0],
}

#[repr(C)]
struct OHUdsFileUri {
    _private: [u8; 0],
}

#[repr(C)]
struct OHPasteboard {
    _private: [u8; 0],
}

#[derive(Clone, Copy)]
struct UdmfHtmlApi {
    record_add_html: unsafe extern "C" fn(*mut OHUdmfRecord, *mut OHUdsHtml) -> c_int,
    record_get_html: unsafe extern "C" fn(*mut OHUdmfRecord, *mut OHUdsHtml) -> c_int,
    uds_create: unsafe extern "C" fn() -> *mut OHUdsHtml,
    uds_destroy: unsafe extern "C" fn(*mut OHUdsHtml),
    uds_set_content: unsafe extern "C" fn(*mut OHUdsHtml, *const c_char) -> c_int,
    uds_get_content: unsafe extern "C" fn(*mut OHUdsHtml) -> *const c_char,
}

#[derive(Clone, Copy)]
struct UdmfFileUriApi {
    record_add_file_uri: unsafe extern "C" fn(*mut OHUdmfRecord, *mut OHUdsFileUri) -> c_int,
    record_get_file_uri: unsafe extern "C" fn(*mut OHUdmfRecord, *mut OHUdsFileUri) -> c_int,
    uds_create: unsafe extern "C" fn() -> *mut OHUdsFileUri,
    uds_destroy: unsafe extern "C" fn(*mut OHUdsFileUri),
    uds_set_file_uri: unsafe extern "C" fn(*mut OHUdsFileUri, *const c_char) -> c_int,
    uds_get_file_uri: unsafe extern "C" fn(*mut OHUdsFileUri) -> *const c_char,
}

#[derive(Clone, Copy)]
struct UdmfApi {
    data_create: unsafe extern "C" fn() -> *mut OHUdmfData,
    data_destroy: unsafe extern "C" fn(*mut OHUdmfData),
    data_add_record: unsafe extern "C" fn(*mut OHUdmfData, *mut OHUdmfRecord) -> c_int,
    data_get_records: unsafe extern "C" fn(*mut OHUdmfData, *mut u32) -> *mut *mut OHUdmfRecord,
    record_create: unsafe extern "C" fn() -> *mut OHUdmfRecord,
    record_destroy: unsafe extern "C" fn(*mut OHUdmfRecord),
    record_add_plain_text: unsafe extern "C" fn(*mut OHUdmfRecord, *mut OHUdsPlainText) -> c_int,
    record_get_plain_text: unsafe extern "C" fn(*mut OHUdmfRecord, *mut OHUdsPlainText) -> c_int,
    plain_text_create: unsafe extern "C" fn() -> *mut OHUdsPlainText,
    plain_text_destroy: unsafe extern "C" fn(*mut OHUdsPlainText),
    plain_text_set_content: unsafe extern "C" fn(*mut OHUdsPlainText, *const c_char) -> c_int,
    plain_text_get_content: unsafe extern "C" fn(*mut OHUdsPlainText) -> *const c_char,
    html: Option<UdmfHtmlApi>,
    file_uri: Option<UdmfFileUriApi>,
}

static UDMF_API: OnceLock<Option<UdmfApi>> = OnceLock::new();

fn udmf_api() -> Result<&'static UdmfApi, FormaError> {
    let cached = UDMF_API.get_or_init(|| {
        // SAFETY: 静态 NUL 结尾共享库名与有效 `RTLD_LAZY` 标志。
        let handle = unsafe { dlopen(c"libudmf.so".as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` 非空且来自 `dlopen`；所有符号签名对齐 sysroot udmf.h / uds.h。
        let core = unsafe {
            (
                load_sym(handle, c"OH_UdmfData_Create"),
                load_sym(handle, c"OH_UdmfData_Destroy"),
                load_sym(handle, c"OH_UdmfData_AddRecord"),
                load_sym(handle, c"OH_UdmfData_GetRecords"),
                load_sym(handle, c"OH_UdmfRecord_Create"),
                load_sym(handle, c"OH_UdmfRecord_Destroy"),
                load_sym(handle, c"OH_UdmfRecord_AddPlainText"),
                load_sym(handle, c"OH_UdmfRecord_GetPlainText"),
                load_sym(handle, c"OH_UdsPlainText_Create"),
                load_sym(handle, c"OH_UdsPlainText_Destroy"),
                load_sym(handle, c"OH_UdsPlainText_SetContent"),
                load_sym(handle, c"OH_UdsPlainText_GetContent"),
            )
        };
        let (
            Some(data_create),
            Some(data_destroy),
            Some(data_add_record),
            Some(data_get_records),
            Some(record_create),
            Some(record_destroy),
            Some(record_add_plain_text),
            Some(record_get_plain_text),
            Some(plain_text_create),
            Some(plain_text_destroy),
            Some(plain_text_set_content),
            Some(plain_text_get_content),
        ) = core
        else {
            // SAFETY: 核心 API 12+ 符号不完整时立即关闭句柄。
            unsafe {
                let _ = dlclose(handle);
            }
            return None;
        };

        // API 12+ HTML symbols loaded atomically; missing symbols degrade gracefully.
        // SAFETY: `handle` is non-null from `dlopen`; signatures match udmf.h:458,605 / uds.h:368-434.
        let html = unsafe {
            match (
                load_sym(handle, c"OH_UdmfRecord_AddHtml"),
                load_sym(handle, c"OH_UdmfRecord_GetHtml"),
                load_sym(handle, c"OH_UdsHtml_Create"),
                load_sym(handle, c"OH_UdsHtml_Destroy"),
                load_sym(handle, c"OH_UdsHtml_SetContent"),
                load_sym(handle, c"OH_UdsHtml_GetContent"),
            ) {
                (
                    Some(record_add_html),
                    Some(record_get_html),
                    Some(uds_create),
                    Some(uds_destroy),
                    Some(uds_set_content),
                    Some(uds_get_content),
                ) => Some(UdmfHtmlApi {
                    record_add_html,
                    record_get_html,
                    uds_create,
                    uds_destroy,
                    uds_set_content,
                    uds_get_content,
                }),
                _ => None,
            }
        };

        // API 13+ FileUri 符号原子加载：全齐为 Some，否则退化为仅支持纯文本/HTML。
        // SAFETY: `handle` 非空且来自 `dlopen`；符号签名对齐 uds.h / udmf.h。
        let file_uri = unsafe {
            match (
                load_sym(handle, c"OH_UdmfRecord_AddFileUri"),
                load_sym(handle, c"OH_UdmfRecord_GetFileUri"),
                load_sym(handle, c"OH_UdsFileUri_Create"),
                load_sym(handle, c"OH_UdsFileUri_Destroy"),
                load_sym(handle, c"OH_UdsFileUri_SetFileUri"),
                load_sym(handle, c"OH_UdsFileUri_GetFileUri"),
            ) {
                (
                    Some(record_add_file_uri),
                    Some(record_get_file_uri),
                    Some(uds_create),
                    Some(uds_destroy),
                    Some(uds_set_file_uri),
                    Some(uds_get_file_uri),
                ) => Some(UdmfFileUriApi {
                    record_add_file_uri,
                    record_get_file_uri,
                    uds_create,
                    uds_destroy,
                    uds_set_file_uri,
                    uds_get_file_uri,
                }),
                _ => None,
            }
        };

        // 故意保持 handle 在进程生命周期内打开，使已解析的函数指针持续有效。
        Some(UdmfApi {
            data_create,
            data_destroy,
            data_add_record,
            data_get_records,
            record_create,
            record_destroy,
            record_add_plain_text,
            record_get_plain_text,
            plain_text_create,
            plain_text_destroy,
            plain_text_set_content,
            plain_text_get_content,
            html,
            file_uri,
        })
    });
    cached.as_ref().ok_or_else(|| {
        forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_UDMF_EXT,
            "libudmf.so unavailable",
        )
    })
}

struct UdmfGuard<T> {
    ptr: *mut T,
    destroy: unsafe extern "C" fn(*mut T),
}

impl<T> Drop for UdmfGuard<T> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` 由对应 `*_Create` 分配且未移交/未重复销毁。
            unsafe { (self.destroy)(self.ptr) };
            self.ptr = ptr::null_mut();
        }
    }
}

/// Owned UDMF payload bundle whose field declaration order enforces LIFO drop:
/// UDS items -> records -> `OH_UdmfData`.
///
/// `PENDING-HARDWARE-OHOS`: verify under HWASan on real device that retaining handles across
/// `Add*` / `SetData` produces no double-free.
struct PackedUdmfData {
    _plain_texts: Vec<UdmfGuard<OHUdsPlainText>>,
    _htmls: Vec<UdmfGuard<OHUdsHtml>>,
    _file_uris: Vec<UdmfGuard<OHUdsFileUri>>,
    _records: Vec<UdmfGuard<OHUdmfRecord>>,
    data: UdmfGuard<OHUdmfData>,
}

fn encode_udmf_data(
    api: &UdmfApi,
    plain_text: Option<&str>,
    html: Option<&str>,
    uri_list: &[String],
) -> Result<PackedUdmfData, FormaError> {
    if html.is_some() && api.html.is_none() {
        return Err(forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_PASTEBOARD_EXT,
            "OH_UdsHtml unavailable",
        ));
    }
    if !uri_list.is_empty() && api.file_uri.is_none() {
        return Err(forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_UDMF_EXT,
            "OH_UdsFileUri unavailable (requires API 13+)",
        ));
    }

    // SAFETY: calling resolved `OH_UdmfData_Create`; null is rejected immediately.
    let data_ptr = unsafe { (api.data_create)() };
    if data_ptr.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "OH_UdmfData_Create returned null".to_owned(),
        });
    }
    let data = UdmfGuard {
        ptr: data_ptr,
        destroy: api.data_destroy,
    };
    let mut records_in: Vec<UdmfGuard<OHUdmfRecord>> = Vec::new();
    let mut plain_texts_in: Vec<UdmfGuard<OHUdsPlainText>> = Vec::new();
    let mut htmls_in: Vec<UdmfGuard<OHUdsHtml>> = Vec::new();
    let mut file_uris_in: Vec<UdmfGuard<OHUdsFileUri>> = Vec::new();

    if let Some(text) = plain_text {
        let c_text = CString::new(text).map_err(|_| FormaError::InvalidOperation {
            reason: "UDMF plain text contains interior NUL byte".to_owned(),
        })?;
        // SAFETY: `OH_UdsPlainText_Create` is paired with `plain_text_destroy`.
        let pt_ptr = unsafe { (api.plain_text_create)() };
        if pt_ptr.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "OH_UdsPlainText_Create returned null".to_owned(),
            });
        }
        let pt = UdmfGuard {
            ptr: pt_ptr,
            destroy: api.plain_text_destroy,
        };
        // SAFETY: `pt.ptr` and NUL-terminated `c_text.as_ptr()` are valid.
        let set_rc = unsafe { (api.plain_text_set_content)(pt.ptr, c_text.as_ptr()) };
        if set_rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("OH_UdsPlainText_SetContent failed rc={set_rc}"),
            });
        }
        // SAFETY: `OH_UdmfRecord_Create` is paired with `record_destroy`.
        let rec_ptr = unsafe { (api.record_create)() };
        if rec_ptr.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "OH_UdmfRecord_Create returned null".to_owned(),
            });
        }
        let rec = UdmfGuard {
            ptr: rec_ptr,
            destroy: api.record_destroy,
        };
        // SAFETY: `rec.ptr` and `pt.ptr` are valid; `PENDING-HARDWARE-OHOS` verify ownership on device.
        let add_pt_rc = unsafe { (api.record_add_plain_text)(rec.ptr, pt.ptr) };
        if add_pt_rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("OH_UdmfRecord_AddPlainText failed rc={add_pt_rc}"),
            });
        }
        // SAFETY: `data.ptr` and `rec.ptr` are valid.
        let add_rec_rc = unsafe { (api.data_add_record)(data.ptr, rec.ptr) };
        if add_rec_rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("OH_UdmfData_AddRecord failed rc={add_rec_rc}"),
            });
        }
        records_in.push(rec);
        plain_texts_in.push(pt);
    }

    if let (Some(html_text), Some(html_api)) = (html, api.html) {
        let c_html = CString::new(html_text).map_err(|_| FormaError::InvalidOperation {
            reason: "UDMF HTML contains interior NUL byte".to_owned(),
        })?;
        // SAFETY: `OH_UdsHtml_Create` is paired with `uds_destroy`.
        let html_ptr = unsafe { (html_api.uds_create)() };
        if html_ptr.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "OH_UdsHtml_Create returned null".to_owned(),
            });
        }
        let html_guard = UdmfGuard {
            ptr: html_ptr,
            destroy: html_api.uds_destroy,
        };
        // SAFETY: `html_guard.ptr` and NUL-terminated `c_html.as_ptr()` are valid.
        let set_rc = unsafe { (html_api.uds_set_content)(html_guard.ptr, c_html.as_ptr()) };
        if set_rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("OH_UdsHtml_SetContent failed rc={set_rc}"),
            });
        }
        // SAFETY: `OH_UdmfRecord_Create` is paired with `record_destroy`.
        let rec_ptr = unsafe { (api.record_create)() };
        if rec_ptr.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "OH_UdmfRecord_Create returned null".to_owned(),
            });
        }
        let rec = UdmfGuard {
            ptr: rec_ptr,
            destroy: api.record_destroy,
        };
        // SAFETY: `rec.ptr` and `html_guard.ptr` are valid; `PENDING-HARDWARE-OHOS` verify ownership on device.
        let add_html_rc = unsafe { (html_api.record_add_html)(rec.ptr, html_guard.ptr) };
        if add_html_rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("OH_UdmfRecord_AddHtml failed rc={add_html_rc}"),
            });
        }
        // SAFETY: `data.ptr` and `rec.ptr` are valid.
        let add_rec_rc = unsafe { (api.data_add_record)(data.ptr, rec.ptr) };
        if add_rec_rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("OH_UdmfData_AddRecord failed rc={add_rec_rc}"),
            });
        }
        records_in.push(rec);
        htmls_in.push(html_guard);
    }

    if let Some(fu_api) = api.file_uri {
        for uri in uri_list {
            let c_uri = CString::new(uri.as_str()).map_err(|_| FormaError::InvalidOperation {
                reason: "UDMF URI contains interior NUL byte".to_owned(),
            })?;
            // SAFETY: `OH_UdsFileUri_Create` is paired with `uds_destroy`.
            let fu_ptr = unsafe { (fu_api.uds_create)() };
            if fu_ptr.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "OH_UdsFileUri_Create returned null".to_owned(),
                });
            }
            let fu = UdmfGuard {
                ptr: fu_ptr,
                destroy: fu_api.uds_destroy,
            };
            // SAFETY: `fu.ptr` and NUL-terminated `c_uri.as_ptr()` are valid.
            let set_rc = unsafe { (fu_api.uds_set_file_uri)(fu.ptr, c_uri.as_ptr()) };
            if set_rc != 0 {
                return Err(FormaError::InvalidOperation {
                    reason: format!("OH_UdsFileUri_SetFileUri failed rc={set_rc}"),
                });
            }
            // SAFETY: `OH_UdmfRecord_Create` is paired with `record_destroy`.
            let rec_ptr = unsafe { (api.record_create)() };
            if rec_ptr.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "OH_UdmfRecord_Create returned null".to_owned(),
                });
            }
            let rec = UdmfGuard {
                ptr: rec_ptr,
                destroy: api.record_destroy,
            };
            // SAFETY: `rec.ptr` and `fu.ptr` are valid; `PENDING-HARDWARE-OHOS` verify ownership on device.
            let add_fu_rc = unsafe { (fu_api.record_add_file_uri)(rec.ptr, fu.ptr) };
            if add_fu_rc != 0 {
                return Err(FormaError::InvalidOperation {
                    reason: format!("OH_UdmfRecord_AddFileUri failed rc={add_fu_rc}"),
                });
            }
            // SAFETY: `data.ptr` and `rec.ptr` are valid.
            let add_rec_rc = unsafe { (api.data_add_record)(data.ptr, rec.ptr) };
            if add_rec_rc != 0 {
                return Err(FormaError::InvalidOperation {
                    reason: format!("OH_UdmfData_AddRecord failed rc={add_rec_rc}"),
                });
            }
            records_in.push(rec);
            file_uris_in.push(fu);
        }
    }

    Ok(PackedUdmfData {
        _plain_texts: plain_texts_in,
        _htmls: htmls_in,
        _file_uris: file_uris_in,
        _records: records_in,
        data,
    })
}

fn copy_uds_cstr(ptr: *const c_char, label: &str) -> Result<String, FormaError> {
    if ptr.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("{label} returned null pointer"),
        });
    }
    // SAFETY: `ptr` is non-null and borrowed from an active `UdmfGuard` for this copy.
    let s = unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| FormaError::InvalidOperation {
            reason: format!("{label} returned invalid UTF-8"),
        })?;
    Ok(s.to_owned())
}

fn decode_udmf_data(
    api: &UdmfApi,
    data_ptr: *mut OHUdmfData,
    uri_cap: usize,
) -> Result<crate::harmonyos::pc_ffi::DecodedUdmfFields, FormaError> {
    let mut count: u32 = 0;
    // SAFETY: returned array and element pointers are borrowed from `data_ptr`; never freed here.
    let records = unsafe { (api.data_get_records)(data_ptr, &mut count) };
    if records.is_null() || count == 0 {
        return Ok((None, None, Vec::new()));
    }
    let n = (count as usize).min(uri_cap.saturating_add(2));
    // SAFETY: `records` is non-null and holds at least `count >= n` borrowed record pointers.
    let rec_slice = unsafe { std::slice::from_raw_parts(records, n) };
    if rec_slice.iter().any(|r| r.is_null()) {
        return Err(FormaError::InvalidOperation {
            reason: "OH_UdmfData_GetRecords contained null record pointer".to_owned(),
        });
    }
    crate::harmonyos::pc_ffi::collect_udmf_records(
        rec_slice,
        uri_cap,
        |rec| {
            // SAFETY: allocates a fresh out-param destroyed at end of this closure.
            let out_pt_ptr = unsafe { (api.plain_text_create)() };
            if out_pt_ptr.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "OH_UdsPlainText_Create(out) returned null".to_owned(),
                });
            }
            let out_pt = UdmfGuard {
                ptr: out_pt_ptr,
                destroy: api.plain_text_destroy,
            };
            // SAFETY: `rec` and `out_pt.ptr` are non-null and valid.
            if unsafe { (api.record_get_plain_text)(rec, out_pt.ptr) } != 0 {
                return Ok(None);
            }
            // SAFETY: `out_pt.ptr` stays live through `copy_uds_cstr`.
            let content_ptr = unsafe { (api.plain_text_get_content)(out_pt.ptr) };
            copy_uds_cstr(content_ptr, "OH_UdsPlainText_GetContent").map(Some)
        },
        |rec| {
            let Some(html_api) = api.html else {
                return Ok(None);
            };
            // SAFETY: allocates a fresh out-param destroyed at end of this closure.
            let out_html_ptr = unsafe { (html_api.uds_create)() };
            if out_html_ptr.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "OH_UdsHtml_Create(out) returned null".to_owned(),
                });
            }
            let out_html = UdmfGuard {
                ptr: out_html_ptr,
                destroy: html_api.uds_destroy,
            };
            // SAFETY: `rec` and `out_html.ptr` are non-null and valid.
            if unsafe { (html_api.record_get_html)(rec, out_html.ptr) } != 0 {
                return Ok(None);
            }
            // SAFETY: `out_html.ptr` stays live through `copy_uds_cstr`.
            let content_ptr = unsafe { (html_api.uds_get_content)(out_html.ptr) };
            copy_uds_cstr(content_ptr, "OH_UdsHtml_GetContent").map(Some)
        },
        |rec| {
            let Some(fu_api) = api.file_uri else {
                return Ok(None);
            };
            // SAFETY: allocates a fresh out-param destroyed at end of this closure.
            let out_fu_ptr = unsafe { (fu_api.uds_create)() };
            if out_fu_ptr.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "OH_UdsFileUri_Create(out) returned null".to_owned(),
                });
            }
            let out_fu = UdmfGuard {
                ptr: out_fu_ptr,
                destroy: fu_api.uds_destroy,
            };
            // SAFETY: `rec` and `out_fu.ptr` are non-null and valid.
            if unsafe { (fu_api.record_get_file_uri)(rec, out_fu.ptr) } != 0 {
                return Ok(None);
            }
            // SAFETY: `out_fu.ptr` stays live through `copy_uds_cstr`.
            let uri_ptr = unsafe { (fu_api.uds_get_file_uri)(out_fu.ptr) };
            copy_uds_cstr(uri_ptr, "OH_UdsFileUri_GetFileUri").map(Some)
        },
    )
}

pub(crate) fn pc_udmf_roundtrip_probe(
    payload: &crate::harmonyos::desktop_2in1::UdmfDropPayload,
) -> Result<crate::harmonyos::desktop_2in1::UdmfDropPayload, FormaError> {
    payload.validate()?;
    let api = udmf_api()?;
    if !payload.uri_list.is_empty() && api.file_uri.is_none() {
        return Err(forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_UDMF_EXT,
            "OH_UdsFileUri unavailable (requires API 13+)",
        ));
    }
    if payload.text.is_none() && payload.uri_list.is_empty() {
        return Ok(crate::harmonyos::desktop_2in1::UdmfDropPayload {
            mime_types: payload.mime_types.clone(),
            text: None,
            uri_list: Vec::new(),
            point: payload.point,
        });
    }
    let packed = encode_udmf_data(api, payload.text.as_deref(), None, &payload.uri_list)?;
    let (out_text, _out_html, out_uris) = decode_udmf_data(
        api,
        packed.data.ptr,
        crate::harmonyos::desktop_2in1::MAX_UDMF_URIS,
    )?;
    if out_text.is_none() && out_uris.is_empty() {
        return Err(FormaError::InvalidOperation {
            reason: "OH_UdmfData_GetRecords returned empty result".to_owned(),
        });
    }
    Ok(crate::harmonyos::desktop_2in1::UdmfDropPayload {
        mime_types: payload.mime_types.clone(),
        text: out_text,
        uri_list: out_uris,
        point: payload.point,
    })
}

#[derive(Clone, Copy)]
struct PasteboardApi {
    create: unsafe extern "C" fn() -> *mut OHPasteboard,
    destroy: unsafe extern "C" fn(*mut OHPasteboard),
    has_data: unsafe extern "C" fn(*mut OHPasteboard) -> bool,
    get_data: unsafe extern "C" fn(*mut OHPasteboard, *mut c_int) -> *mut OHUdmfData,
    set_data: unsafe extern "C" fn(*mut OHPasteboard, *mut OHUdmfData) -> c_int,
    clear_data: unsafe extern "C" fn(*mut OHPasteboard) -> c_int,
}

static PASTEBOARD_API: OnceLock<Option<PasteboardApi>> = OnceLock::new();

fn pasteboard_api() -> Result<&'static PasteboardApi, FormaError> {
    let cached = PASTEBOARD_API.get_or_init(|| {
        // SAFETY: static NUL-terminated library name with valid `RTLD_LAZY` flag (`COMPAT_API=12`).
        let handle = unsafe { dlopen(c"libpasteboard.so".as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` is non-null from `dlopen`; signatures match oh_pasteboard.h (API 13).
        let syms = unsafe {
            (
                load_sym(handle, c"OH_Pasteboard_Create"),
                load_sym(handle, c"OH_Pasteboard_Destroy"),
                load_sym(handle, c"OH_Pasteboard_HasData"),
                load_sym(handle, c"OH_Pasteboard_GetData"),
                load_sym(handle, c"OH_Pasteboard_SetData"),
                load_sym(handle, c"OH_Pasteboard_ClearData"),
            )
        };
        if let (
            Some(create),
            Some(destroy),
            Some(has_data),
            Some(get_data),
            Some(set_data),
            Some(clear_data),
        ) = syms
        {
            // Keep `handle` open for process lifetime so resolved function pointers stay valid.
            Some(PasteboardApi {
                create,
                destroy,
                has_data,
                get_data,
                set_data,
                clear_data,
            })
        } else {
            // SAFETY: incomplete symbol table; close handle immediately.
            unsafe {
                let _ = dlclose(handle);
            }
            None
        }
    });
    cached.as_ref().ok_or_else(|| {
        forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_PASTEBOARD_EXT,
            "libpasteboard.so unavailable (requires API 13+)",
        )
    })
}

struct PasteboardGuard(*mut OHPasteboard, unsafe extern "C" fn(*mut OHPasteboard));

impl Drop for PasteboardGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was created by `OH_Pasteboard_Create` and not destroyed yet.
            unsafe { (self.1)(self.0) };
            self.0 = ptr::null_mut();
        }
    }
}

/// Read rich clipboard payload via lazily-loaded `OH_Pasteboard` + `libudmf.so` (`SPEC-V5-05-R3`).
pub(crate) fn ohos_read_pasteboard_payload() -> Result<forma_kernel::ClipboardPayload, FormaError> {
    let pb_api = pasteboard_api()?;
    let udmf = udmf_api()?;
    // SAFETY: calling resolved `OH_Pasteboard_Create`; paired with `PasteboardGuard`.
    let pb_ptr = unsafe { (pb_api.create)() };
    if pb_ptr.is_null() {
        return Err(forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_PASTEBOARD_EXT,
            "OH_Pasteboard_Create returned null",
        ));
    }
    let pb = PasteboardGuard(pb_ptr, pb_api.destroy);
    // SAFETY: `pb.0` is non-null and live.
    if !unsafe { (pb_api.has_data)(pb.0) } {
        return Ok(forma_kernel::ClipboardPayload::default());
    }
    let mut status: c_int = 0;
    // SAFETY: `pb.0` and `&mut status` are valid; any non-null returned `OH_UdmfData*` is owned by
    // the caller and immediately wrapped in `UdmfGuard` before inspecting `status`.
    let raw_data = unsafe { (pb_api.get_data)(pb.0, &mut status) };
    // Use lazy `.then` so a null pointer never constructs a dummy `UdmfGuard`.
    let data_guard = (!raw_data.is_null()).then(|| UdmfGuard {
        ptr: raw_data,
        destroy: udmf.data_destroy,
    });
    let Some(data) = crate::harmonyos::pc_ffi::destroy_udmf_on_err_if_nonnull(
        status,
        data_guard,
        "OH_Pasteboard_GetData",
    )?
    else {
        return Ok(forma_kernel::ClipboardPayload::default());
    };
    let (plain_text, html, file_uris) =
        decode_udmf_data(udmf, data.ptr, forma_kernel::MAX_CLIPBOARD_FILE_URIS)?;
    let payload = forma_kernel::ClipboardPayload {
        plain_text,
        html,
        image_rgba: None,
        file_uris,
    };
    crate::common::drag_drop::validate_platform_clipboard_payload(&payload)?;
    Ok(payload)
}

/// Write rich clipboard payload via lazily-loaded `OH_Pasteboard` + `libudmf.so` (`SPEC-V5-05-R3`).
pub(crate) fn ohos_write_pasteboard_payload(
    payload: &forma_kernel::ClipboardPayload,
) -> Result<(), FormaError> {
    crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
    if payload.image_rgba.is_some() {
        return Err(forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_PASTEBOARD_EXT,
            "OH_UdsPixelMap requires OH_PixelmapNative bridge",
        ));
    }
    let pb_api = pasteboard_api()?;
    let udmf = udmf_api()?;
    // SAFETY: calling resolved `OH_Pasteboard_Create`; paired with `PasteboardGuard`.
    let pb_ptr = unsafe { (pb_api.create)() };
    if pb_ptr.is_null() {
        return Err(forma_runtime::capability_denied(
            crate::harmonyos::pc_ffi::OHOS_PASTEBOARD_EXT,
            "OH_Pasteboard_Create returned null",
        ));
    }
    let pb = PasteboardGuard(pb_ptr, pb_api.destroy);
    if payload.is_empty() {
        // SAFETY: `pb.0` is non-null and live.
        let rc = unsafe { (pb_api.clear_data)(pb.0) };
        return if rc == 0 {
            Ok(())
        } else {
            Err(crate::harmonyos::pc_ffi::map_pasteboard_err_code(
                rc,
                "OH_Pasteboard_ClearData",
            ))
        };
    }
    let packed = encode_udmf_data(
        udmf,
        payload.plain_text.as_deref(),
        payload.html.as_deref(),
        &payload.file_uris,
    )?;
    // SAFETY: `pb.0` and `packed.data.ptr` are non-null and live throughout `SetData`.
    let rc = unsafe { (pb_api.set_data)(pb.0, packed.data.ptr) };
    if rc == 0 {
        Ok(())
    } else {
        Err(crate::harmonyos::pc_ffi::map_pasteboard_err_code(
            rc,
            "OH_Pasteboard_SetData",
        ))
    }
}

// ---------------------------------------------------------------------------
// Hybrid native view lazy loader (`OH_ArkUI_NodeContent`, SPEC-V4-06-R1)
//
// Follows WINDOW_MANAGER_API: keeps `dlopen` handle open for process lifetime
// once all symbols resolve, and calls `dlclose` only on missing-symbol failure.
// Never uses probe-only `DlHandleGuard` here.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct NodeContentApi {
    add_node: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    remove_node: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
}

static NODE_CONTENT_API: OnceLock<Option<NodeContentApi>> = OnceLock::new();

#[derive(Clone, Copy)]
struct AbiV3NodeContentHooks {
    mount: unsafe extern "C" fn(u64, u64, u64, f32, f32, f32, f32, f32, i32, u8) -> i32,
    sync: unsafe extern "C" fn(u64, u64, u64, f32, f32, f32, f32, f32, i32, u8) -> i32,
    unmount: unsafe extern "C" fn(u64, u64, u64) -> i32,
}

static ABI_V3_NODE_CONTENT_API: OnceLock<Option<AbiV3NodeContentHooks>> = OnceLock::new();

fn node_content_api(ext: &'static str) -> Result<&'static NodeContentApi, FormaError> {
    let cached = NODE_CONTENT_API.get_or_init(|| {
        // SAFETY: Static NUL-terminated shared library name and valid `RTLD_LAZY` flag.
        let handle = unsafe { dlopen(c"libace_ndk.z.so".as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` is non-null from `dlopen` above.
        let add_node = unsafe { load_sym(handle, c"OH_ArkUI_NodeContent_AddNode") };
        // SAFETY: `handle` is non-null from `dlopen` above.
        let remove_node = unsafe { load_sym(handle, c"OH_ArkUI_NodeContent_RemoveNode") };
        if let (Some(add_node), Some(remove_node)) = (add_node, remove_node) {
            // Keep `handle` open for process lifetime so resolved function pointers stay valid.
            Some(NodeContentApi {
                add_node,
                remove_node,
            })
        } else {
            // SAFETY: Close uncached handle when any required symbol is missing to avoid leaking.
            unsafe {
                let _ = dlclose(handle);
            }
            None
        }
    });
    cached.as_ref().ok_or_else(|| {
        forma_runtime::capability_denied(
            ext,
            "libace_ndk.z.so OH_ArkUI_NodeContent symbols unavailable",
        )
    })
}

fn abi_v3_node_content_api(
    ext: &'static str,
) -> Result<&'static AbiV3NodeContentHooks, FormaError> {
    let cached = ABI_V3_NODE_CONTENT_API.get_or_init(|| {
        // SAFETY: Static NUL-terminated library name with verified `RTLD_LAZY | RTLD_NOLOAD` flags.
        let handle = unsafe { dlopen(c"libforma_ohos_napi.so".as_ptr(), RTLD_LAZY | RTLD_NOLOAD) };
        if !handle.is_null() {
            // SAFETY: `handle` is non-null from `dlopen` above; symbol names are static NUL-terminated strings.
            let mount = unsafe { load_sym(handle, c"forma_ohos_node_content_mount") };
            // SAFETY: `handle` is non-null from `dlopen` above; symbol names are static NUL-terminated strings.
            let sync = unsafe { load_sym(handle, c"forma_ohos_node_content_sync") };
            // SAFETY: `handle` is non-null from `dlopen` above; symbol names are static NUL-terminated strings.
            let unmount = unsafe { load_sym(handle, c"forma_ohos_node_content_unmount") };
            if let (Some(mount), Some(sync), Some(unmount)) = (mount, sync, unmount) {
                // Keep `handle` open for process lifetime so resolved function pointers stay valid.
                return Some(AbiV3NodeContentHooks {
                    mount,
                    sync,
                    unmount,
                });
            }
            // SAFETY: Close uncached handle when any required symbol is missing to avoid leaking.
            unsafe {
                let _ = dlclose(handle);
            }
            return None;
        }
        // Fallback for statically linked hosts/tests (`RTLD_DEFAULT` allocates no handle to close).
        // SAFETY: `RTLD_DEFAULT` is valid per OHOS `dlfcn.h`; symbol names are static NUL-terminated strings.
        let mount = unsafe { load_sym(RTLD_DEFAULT, c"forma_ohos_node_content_mount") };
        // SAFETY: `RTLD_DEFAULT` is valid per OHOS `dlfcn.h`; symbol names are static NUL-terminated strings.
        let sync = unsafe { load_sym(RTLD_DEFAULT, c"forma_ohos_node_content_sync") };
        // SAFETY: `RTLD_DEFAULT` is valid per OHOS `dlfcn.h`; symbol names are static NUL-terminated strings.
        let unmount = unsafe { load_sym(RTLD_DEFAULT, c"forma_ohos_node_content_unmount") };
        match (mount, sync, unmount) {
            (Some(mount), Some(sync), Some(unmount)) => Some(AbiV3NodeContentHooks {
                mount,
                sync,
                unmount,
            }),
            _ => None,
        }
    });
    cached.as_ref().ok_or_else(|| {
        forma_runtime::capability_denied(
            ext,
            "forma_ohos_node_content_{mount,sync,unmount} ABI v3 symbols unavailable",
        )
    })
}

fn map_abi_v3_rc(ext: &'static str, rc: i32) -> Result<(), FormaError> {
    if rc >= 0 {
        return Ok(());
    }
    if rc == -4 {
        return Err(forma_runtime::capability_denied(
            ext,
            "C-ABI v3 NodeContent hooks not registered",
        ));
    }
    Err(FormaError::InvalidOperation {
        reason: format!("{ext} C-ABI v3 node_content failed rc={rc}"),
    })
}

pub(crate) fn ohos_node_content_mount(
    ext: &'static str,
    content_handle: u64,
    view_id: forma_kernel::NativeViewId,
    geom: &crate::harmonyos::hybrid::OhosHybridGeometry,
) -> Result<(), FormaError> {
    let api = node_content_api(ext)?;
    let _ = (api.add_node, api.remove_node);
    if content_handle == 0 {
        return Err(forma_runtime::capability_denied(
            ext,
            "ArkUI_NodeContentHandle not attached",
        ));
    }
    let abi = abi_v3_node_content_api(ext)?;
    let packed_id = crate::hybrid::pack_native_view_id(view_id);
    // SAFETY: `abi.mount` matches Wave 43 C-ABI v3 `forma_ohos_node_content_mount` signature
    // and `content_handle` was verified non-zero above.
    let rc = unsafe {
        (abi.mount)(
            content_handle,
            geom.window_id,
            packed_id,
            geom.visible_rect.x,
            geom.visible_rect.y,
            geom.visible_rect.width,
            geom.visible_rect.height,
            geom.clip_radius,
            geom.z_order,
            u8::from(geom.hidden),
        )
    };
    map_abi_v3_rc(ext, rc)
}

pub(crate) fn ohos_node_content_sync(
    ext: &'static str,
    content_handle: u64,
    view_id: forma_kernel::NativeViewId,
    geom: &crate::harmonyos::hybrid::OhosHybridGeometry,
) -> Result<(), FormaError> {
    let api = node_content_api(ext)?;
    let _ = (api.add_node, api.remove_node);
    if content_handle == 0 {
        return Err(forma_runtime::capability_denied(
            ext,
            "ArkUI_NodeContentHandle not attached",
        ));
    }
    let abi = abi_v3_node_content_api(ext)?;
    let packed_id = crate::hybrid::pack_native_view_id(view_id);
    // SAFETY: `abi.sync` matches Wave 43 C-ABI v3 `forma_ohos_node_content_sync` signature
    // and `content_handle` was verified non-zero above.
    let rc = unsafe {
        (abi.sync)(
            content_handle,
            geom.window_id,
            packed_id,
            geom.visible_rect.x,
            geom.visible_rect.y,
            geom.visible_rect.width,
            geom.visible_rect.height,
            geom.clip_radius,
            geom.z_order,
            u8::from(geom.hidden),
        )
    };
    map_abi_v3_rc(ext, rc)
}

pub(crate) fn ohos_node_content_unmount(
    ext: &'static str,
    content_handle: u64,
    window_id: u64,
    view_id: forma_kernel::NativeViewId,
) -> Result<(), FormaError> {
    // Skip `node_content_api(ext)` probe so teardown never stalls if symbols were not cached.
    if content_handle == 0 {
        return Err(forma_runtime::capability_denied(
            ext,
            "ArkUI_NodeContentHandle not attached",
        ));
    }
    let abi = abi_v3_node_content_api(ext)?;
    let packed_id = crate::hybrid::pack_native_view_id(view_id);
    // SAFETY: `abi.unmount` matches Wave 43 C-ABI v3 `forma_ohos_node_content_unmount` signature
    // and `content_handle` was verified non-zero above.
    let rc = unsafe { (abi.unmount)(content_handle, window_id, packed_id) };
    map_abi_v3_rc(ext, rc)
}

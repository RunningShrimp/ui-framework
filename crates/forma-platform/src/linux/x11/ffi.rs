#![allow(unsafe_code)]
//! Linux-only `unsafe` FFI boundary for X11: lazy `dlopen` of `libxcb.so.1` & `libvulkan.so.1`,
//! exact-ABI `VkSurfaceKHR` trial probe (avoiding `wgpu-hal`'s `.expect()` panic when a driver
//! rejects `vkCreateXcbSurfaceKHR`), and RAII SysV `MIT-SHM` segment management.

use std::ffi::{c_int, c_void};
use std::ptr;

use forma_kernel::FormaError;
use forma_runtime::capability_denied;

use super::wire::{EXT, invalid_op};

const IPC_PRIVATE: c_int = 0;
const IPC_CREAT: c_int = 0o1000;
const IPC_RMID: c_int = 0;
const MAP_FAILED_ADDR: usize = !0usize;

unsafe extern "C" {
    fn shmget(key: c_int, size: usize, shmflg: c_int) -> c_int;
    fn shmat(shmid: c_int, shmaddr: *const c_void, shmflg: c_int) -> *mut c_void;
    fn shmdt(shmaddr: *const c_void) -> c_int;
    fn shmctl(shmid: c_int, cmd: c_int, buf: *mut c_void) -> c_int;
}

/// RAII SysV MIT-SHM segment handling `MAP_FAILED` and `IPC_RMID` cleanup safely.
pub(super) struct ShmSegment {
    shmid: c_int,
    ptr: *mut c_void,
    len: usize,
    removed: bool,
}

// SAFETY: `ShmSegment` owns its mapping exclusively and accesses it only through `&mut self`.
unsafe impl Send for ShmSegment {}

impl ShmSegment {
    pub(super) fn create(byte_len: usize) -> Result<Self, FormaError> {
        if byte_len == 0 || byte_len > isize::MAX as usize {
            return Err(invalid_op(format!("invalid MIT-SHM byte_len={byte_len}")));
        }
        // SAFETY: `IPC_PRIVATE` creates an anonymous private segment sized `byte_len`.
        let shmid = unsafe { shmget(IPC_PRIVATE, byte_len, IPC_CREAT | 0o600) };
        if shmid < 0 {
            return Err(capability_denied(
                EXT,
                format!("shmget failed: {}", std::io::Error::last_os_error()),
            ));
        }
        // SAFETY: `shmid` is a valid segment ID returned by `shmget`.
        let ptr = unsafe { shmat(shmid, ptr::null(), 0) };
        if ptr as usize == MAP_FAILED_ADDR {
            // SAFETY: Remove segment immediately without calling `shmdt(MAP_FAILED)`.
            unsafe {
                let _ = shmctl(shmid, IPC_RMID, ptr::null_mut());
            }
            return Err(capability_denied(
                EXT,
                format!("shmat failed: {}", std::io::Error::last_os_error()),
            ));
        }
        Ok(Self {
            shmid,
            ptr,
            len: byte_len,
            removed: false,
        })
    }

    pub(super) fn shmid_u32(&self) -> Result<u32, FormaError> {
        u32::try_from(self.shmid).map_err(|_| invalid_op("negative shmid"))
    }

    pub(super) fn mark_rmid(&mut self) {
        if !self.removed {
            // SAFETY: `self.shmid` is valid; `IPC_RMID` schedules kernel reclamation after last detach.
            unsafe {
                let _ = shmctl(self.shmid, IPC_RMID, ptr::null_mut());
            }
            self.removed = true;
        }
    }

    pub(super) fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `self.ptr` is a valid non-`MAP_FAILED` mapping of exact length `self.len <= isize::MAX`.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.cast::<u8>(), self.len) }
    }
}

impl Drop for ShmSegment {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.ptr as usize != MAP_FAILED_ADDR {
            // SAFETY: `self.ptr` was returned by `shmat` and caller detached/synced `ShmDetach` first.
            unsafe {
                let _ = shmdt(self.ptr);
            }
            self.ptr = ptr::null_mut();
        }
        self.mark_rmid();
    }
}

#[cfg(feature = "gpu")]
pub(super) use vk_xcb::{X11GpuBridge, probe_vulkan_xcb_available};

#[cfg(feature = "gpu")]
mod vk_xcb {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::OnceLock;

    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use super::super::wire::{EXT, invalid_op};

    const RTLD_LAZY: c_int = 1;

    const VK_SUCCESS: i32 = 0;
    const VK_INCOMPLETE: i32 = 5;
    const VK_MAX_EXTENSION_NAME_SIZE: usize = 256;
    const MAX_VK_EXTS: u32 = 4096;
    const VK_STRUCTURE_TYPE_APPLICATION_INFO: i32 = 0;
    const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: i32 = 1;
    const VK_STRUCTURE_TYPE_XCB_SURFACE_CREATE_INFO_KHR: i32 = 1_000_005_000;
    const VK_API_VERSION_1_0: u32 = 1 << 22;

    const VK_KHR_SURFACE_EXT: &CStr = c"VK_KHR_surface";
    const VK_KHR_XCB_SURFACE_EXT: &CStr = c"VK_KHR_xcb_surface";

    type VkInstance = *mut c_void;
    type VkPhysicalDevice = *mut c_void;
    type VkSurfaceKHR = u64;

    type PfnXcbConnect = unsafe extern "C" fn(*const c_char, *mut c_int) -> *mut c_void;
    type PfnXcbConnectionHasError = unsafe extern "C" fn(*mut c_void) -> c_int;
    type PfnXcbDisconnect = unsafe extern "C" fn(*mut c_void);

    type PfnVkEnumerateInstanceExtensionProperties =
        unsafe extern "C" fn(*const c_char, *mut u32, *mut VkExtensionProperties) -> i32;
    type PfnVkCreateInstance =
        unsafe extern "C" fn(*const VkInstanceCreateInfo, *const c_void, *mut VkInstance) -> i32;
    type PfnVkDestroyInstance = unsafe extern "C" fn(VkInstance, *const c_void);
    type PfnVkGetInstanceProcAddr = unsafe extern "C" fn(VkInstance, *const c_char) -> *mut c_void;
    type PfnVkEnumeratePhysicalDevices =
        unsafe extern "C" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> i32;
    type PfnVkGetPhysicalDeviceQueueFamilyProperties =
        unsafe extern "C" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties);
    type PfnVkCreateXcbSurfaceKHR = unsafe extern "C" fn(
        VkInstance,
        *const VkXcbSurfaceCreateInfoKHR,
        *const c_void,
        *mut VkSurfaceKHR,
    ) -> i32;
    type PfnVkDestroySurfaceKHR = unsafe extern "C" fn(VkInstance, VkSurfaceKHR, *const c_void);
    type PfnVkGetPhysicalDeviceXcbPresentationSupportKHR =
        unsafe extern "C" fn(VkPhysicalDevice, u32, *mut c_void, u32) -> u32;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    unsafe fn load_sym<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
        if std::mem::size_of::<T>() != std::mem::size_of::<*mut c_void>() {
            return None;
        }
        // SAFETY: Caller guarantees `handle` is a valid non-null dlopen handle and `name` is NUL-terminated.
        let sym = unsafe { dlsym(handle, name.as_ptr()) };
        if sym.is_null() {
            return None;
        }
        // SAFETY: `size_of::<T>() == size_of::<*mut c_void>()` was verified above; on Linux ELF targets
        // data and function pointers share width and alignment, and `sym` is non-null.
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&sym) })
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkExtensionProperties {
        extension_name: [u8; VK_MAX_EXTENSION_NAME_SIZE],
        spec_version: u32,
    }

    #[repr(C)]
    struct VkApplicationInfo {
        s_type: i32,
        p_next: *const c_void,
        p_application_name: *const c_char,
        application_version: u32,
        p_engine_name: *const c_char,
        engine_version: u32,
        api_version: u32,
    }

    #[repr(C)]
    struct VkInstanceCreateInfo {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        p_application_info: *const VkApplicationInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const c_char,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const c_char,
    }

    #[repr(C)]
    struct VkXcbSurfaceCreateInfoKHR {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        connection: *mut c_void,
        window: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct VkQueueFamilyProperties {
        queue_flags: u32,
        queue_count: u32,
        timestamp_valid_bits: u32,
        min_image_transfer_granularity: [u32; 3],
    }

    struct X11FfiTable {
        xcb_connect: PfnXcbConnect,
        xcb_connection_has_error: PfnXcbConnectionHasError,
        xcb_disconnect: PfnXcbDisconnect,
        vk_enumerate_ext: PfnVkEnumerateInstanceExtensionProperties,
        vk_create_instance: PfnVkCreateInstance,
        vk_destroy_instance: PfnVkDestroyInstance,
        vk_get_instance_proc_addr: PfnVkGetInstanceProcAddr,
        vk_enumerate_physical_devices: PfnVkEnumeratePhysicalDevices,
        vk_get_qf_props: PfnVkGetPhysicalDeviceQueueFamilyProperties,
    }

    // SAFETY: Loaded C function pointers from permanently opened shared libraries are immutable and thread-safe.
    unsafe impl Send for X11FfiTable {}
    // SAFETY: Same as Send above; symbols are never unloaded (no `dlclose`).
    unsafe impl Sync for X11FfiTable {}

    static FFI_TABLE: OnceLock<Option<X11FfiTable>> = OnceLock::new();

    fn ffi_table() -> Option<&'static X11FfiTable> {
        FFI_TABLE
            .get_or_init(|| {
                // SAFETY: Static NUL-terminated library names with RTLD_LAZY (1); handles are intentionally
                // never dlclosed so graphics drivers remain mapped for process lifetime.
                let xcb = unsafe { dlopen(c"libxcb.so.1".as_ptr(), RTLD_LAZY) };
                let vk = unsafe { dlopen(c"libvulkan.so.1".as_ptr(), RTLD_LAZY) };
                if xcb.is_null() || vk.is_null() {
                    return None;
                }
                // SAFETY: `xcb` and `vk` are non-null handles from `dlopen`; symbol names are static C strings.
                unsafe {
                    Some(X11FfiTable {
                        xcb_connect: load_sym(xcb, c"xcb_connect")?,
                        xcb_connection_has_error: load_sym(xcb, c"xcb_connection_has_error")?,
                        xcb_disconnect: load_sym(xcb, c"xcb_disconnect")?,
                        vk_enumerate_ext: load_sym(vk, c"vkEnumerateInstanceExtensionProperties")?,
                        vk_create_instance: load_sym(vk, c"vkCreateInstance")?,
                        vk_destroy_instance: load_sym(vk, c"vkDestroyInstance")?,
                        vk_get_instance_proc_addr: load_sym(vk, c"vkGetInstanceProcAddr")?,
                        vk_enumerate_physical_devices: load_sym(vk, c"vkEnumeratePhysicalDevices")?,
                        vk_get_qf_props: load_sym(vk, c"vkGetPhysicalDeviceQueueFamilyProperties")?,
                    })
                }
            })
            .as_ref()
    }

    /// Owned `xcb_connection_t` handle guaranteed to disconnect on drop (even on connect error).
    pub(super) struct XcbNativeConnection {
        ptr: *mut c_void,
        screen: c_int,
        disconnect: PfnXcbDisconnect,
    }

    // SAFETY: `X11Surface` owns `XcbNativeConnection` exclusively and synchronizes access via `&mut self`.
    unsafe impl Send for XcbNativeConnection {}

    impl XcbNativeConnection {
        pub(super) fn connect(display: Option<&str>) -> Result<Self, FormaError> {
            let table = ffi_table().ok_or_else(|| {
                capability_denied(EXT, "libxcb.so.1 or libvulkan.so.1 unavailable")
            })?;
            let display_c = match display {
                Some(d) => Some(
                    CString::new(d)
                        .map_err(|_| invalid_op("X11 display string contains NUL byte"))?,
                ),
                None => None,
            };
            let ptr_arg = display_c.as_ref().map_or(ptr::null(), |s| s.as_ptr());
            let mut screen: c_int = 0;
            // SAFETY: `ptr_arg` is either NULL or a live NUL-terminated C string; `screen` is a valid out-param.
            let raw = unsafe { (table.xcb_connect)(ptr_arg, &mut screen) };
            if raw.is_null() {
                return Err(capability_denied(EXT, "xcb_connect returned null"));
            }
            // Wrap BEFORE checking error so Drop always calls `xcb_disconnect` on error connections.
            let conn = Self {
                ptr: raw,
                screen,
                disconnect: table.xcb_disconnect,
            };
            // SAFETY: `conn.ptr` is a valid non-null pointer from `xcb_connect`.
            let err = unsafe { (table.xcb_connection_has_error)(conn.ptr) };
            if err != 0 {
                return Err(capability_denied(
                    EXT,
                    format!("xcb_connect failed with error {err}"),
                ));
            }
            if conn.screen != 0 {
                return Err(capability_denied(
                    EXT,
                    format!("Vulkan XCB bridge requires screen 0 (got {})", conn.screen),
                ));
            }
            Ok(conn)
        }

        pub(super) fn as_raw_u64(&self) -> u64 {
            self.ptr as usize as u64
        }
    }

    impl Drop for XcbNativeConnection {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` was returned by `xcb_connect` and has not been disconnected yet.
                unsafe { (self.disconnect)(self.ptr) };
                self.ptr = ptr::null_mut();
            }
        }
    }

    struct VkInstanceGuard {
        inst: VkInstance,
        destroy: PfnVkDestroyInstance,
    }

    impl Drop for VkInstanceGuard {
        fn drop(&mut self) {
            if !self.inst.is_null() {
                // SAFETY: `self.inst` was created by `vkCreateInstance` and all child surfaces are destroyed first.
                unsafe { (self.destroy)(self.inst, ptr::null()) };
                self.inst = ptr::null_mut();
            }
        }
    }

    /// Checks whether `VK_KHR_surface` + `VK_KHR_xcb_surface` exist and `xcb_connect` reaches screen `0`.
    /// Called once during `X11Surface::connect()` to populate the cached `vulkan_xcb_probe` flag.
    pub(in super::super) fn probe_vulkan_xcb_available(display: Option<&str>) -> bool {
        let Some(table) = ffi_table() else {
            return false;
        };
        if !has_required_vk_extensions(table) {
            return false;
        }
        XcbNativeConnection::connect(display).is_ok()
    }

    fn has_required_vk_extensions(table: &X11FfiTable) -> bool {
        for _ in 0..2 {
            let mut count: u32 = 0;
            // SAFETY: `pLayerName` is NULL, `count` is valid, and `pProperties` is NULL to query length.
            let rc = unsafe { (table.vk_enumerate_ext)(ptr::null(), &mut count, ptr::null_mut()) };
            if rc != VK_SUCCESS || count == 0 || count > MAX_VK_EXTS {
                return false;
            }
            let mut props = vec![
                VkExtensionProperties {
                    extension_name: [0u8; VK_MAX_EXTENSION_NAME_SIZE],
                    spec_version: 0,
                };
                count as usize
            ];
            // SAFETY: `props` holds `count` writable `VkExtensionProperties` entries.
            let fill_rc =
                unsafe { (table.vk_enumerate_ext)(ptr::null(), &mut count, props.as_mut_ptr()) };
            match fill_rc {
                VK_SUCCESS => {
                    let n = props.len().min(count as usize);
                    let mut has_surface = false;
                    let mut has_xcb = false;
                    for p in &props[..n] {
                        if let Ok(name) = CStr::from_bytes_until_nul(&p.extension_name) {
                            if name == VK_KHR_SURFACE_EXT {
                                has_surface = true;
                            } else if name == VK_KHR_XCB_SURFACE_EXT {
                                has_xcb = true;
                            }
                        }
                    }
                    return has_surface && has_xcb;
                }
                VK_INCOMPLETE => continue,
                _ => return false,
            }
        }
        false
    }

    unsafe fn load_instance_fn<T: Copy>(
        table: &X11FfiTable,
        inst: VkInstance,
        name: &CStr,
    ) -> Option<T> {
        if std::mem::size_of::<T>() != std::mem::size_of::<*mut c_void>() {
            return None;
        }
        // SAFETY: `inst` is a live `VkInstance` and `name` is a static NUL-terminated C string.
        let sym = unsafe { (table.vk_get_instance_proc_addr)(inst, name.as_ptr()) };
        if sym.is_null() {
            return None;
        }
        // SAFETY: Pointer width/alignment verified above; `sym` is non-null.
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&sym) })
    }

    /// Runs a trial `vkGetPhysicalDeviceXcbPresentationSupportKHR` + `vkCreateXcbSurfaceKHR` +
    /// `vkDestroySurfaceKHR` on the exact `XcbNativeConnection` and `window_id` before invoking
    /// `GpuWindowBackend::attach`, preventing `wgpu-hal`'s internal `.expect()` panic on runtime failure.
    fn probe_vulkan_xcb_window(
        conn: &XcbNativeConnection,
        window_id: u32,
        visual_id: u32,
    ) -> Result<(), FormaError> {
        let table = ffi_table()
            .ok_or_else(|| capability_denied(EXT, "libxcb.so.1 or libvulkan.so.1 unavailable"))?;
        if !has_required_vk_extensions(table) {
            return Err(capability_denied(
                EXT,
                "Vulkan instance missing VK_KHR_surface or VK_KHR_xcb_surface",
            ));
        }
        let ext_ptrs = [VK_KHR_SURFACE_EXT.as_ptr(), VK_KHR_XCB_SURFACE_EXT.as_ptr()];
        let app_info = VkApplicationInfo {
            s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            p_next: ptr::null(),
            p_application_name: c"FormaUI".as_ptr(),
            application_version: 1,
            p_engine_name: c"FormaUI".as_ptr(),
            engine_version: 1,
            api_version: VK_API_VERSION_1_0,
        };
        let create_info = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &app_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: ext_ptrs.len() as u32,
            pp_enabled_extension_names: ext_ptrs.as_ptr(),
        };
        let mut inst: VkInstance = ptr::null_mut();
        // SAFETY: All pointers in `create_info` and `app_info` remain live for the duration of the call.
        let rc = unsafe { (table.vk_create_instance)(&create_info, ptr::null(), &mut inst) };
        if rc != VK_SUCCESS || inst.is_null() {
            return Err(capability_denied(
                EXT,
                format!("vkCreateInstance for XCB probe failed rc={rc}"),
            ));
        }
        let inst_guard = VkInstanceGuard {
            inst,
            destroy: table.vk_destroy_instance,
        };

        // SAFETY: `inst_guard.inst` is a live `VkInstance` created above.
        let (create_xcb, destroy_surface, xcb_present_support): (
            PfnVkCreateXcbSurfaceKHR,
            PfnVkDestroySurfaceKHR,
            PfnVkGetPhysicalDeviceXcbPresentationSupportKHR,
        ) = unsafe {
            (
                load_instance_fn(table, inst_guard.inst, c"vkCreateXcbSurfaceKHR")
                    .ok_or_else(|| capability_denied(EXT, "vkCreateXcbSurfaceKHR unavailable"))?,
                load_instance_fn(table, inst_guard.inst, c"vkDestroySurfaceKHR")
                    .ok_or_else(|| capability_denied(EXT, "vkDestroySurfaceKHR unavailable"))?,
                load_instance_fn(
                    table,
                    inst_guard.inst,
                    c"vkGetPhysicalDeviceXcbPresentationSupportKHR",
                )
                .ok_or_else(|| {
                    capability_denied(
                        EXT,
                        "vkGetPhysicalDeviceXcbPresentationSupportKHR unavailable",
                    )
                })?,
            )
        };

        let mut pd_count: u32 = 0;
        // SAFETY: Querying physical device count on a valid instance.
        let pd_rc = unsafe {
            (table.vk_enumerate_physical_devices)(inst_guard.inst, &mut pd_count, ptr::null_mut())
        };
        if pd_rc != VK_SUCCESS || pd_count == 0 {
            return Err(capability_denied(
                EXT,
                "no Vulkan physical devices available for XCB presentation",
            ));
        }
        let mut pds = vec![ptr::null_mut(); pd_count as usize];
        // SAFETY: `pds` holds `pd_count` writable slots.
        let pd_fill = unsafe {
            (table.vk_enumerate_physical_devices)(inst_guard.inst, &mut pd_count, pds.as_mut_ptr())
        };
        if pd_fill != VK_SUCCESS && pd_fill != VK_INCOMPLETE {
            return Err(capability_denied(
                EXT,
                format!("vkEnumeratePhysicalDevices failed rc={pd_fill}"),
            ));
        }
        let mut supported = false;
        for &pd in pds.iter().take(pd_count as usize) {
            let mut qf_count: u32 = 0;
            // SAFETY: Querying queue family count on valid physical device.
            unsafe { (table.vk_get_qf_props)(pd, &mut qf_count, ptr::null_mut()) };
            for qf in 0..qf_count {
                // SAFETY: `pd` and `conn.ptr` are live; `visual_id` is the window's root visual.
                if unsafe { xcb_present_support(pd, qf, conn.ptr, visual_id) } != 0 {
                    supported = true;
                    break;
                }
            }
            if supported {
                break;
            }
        }
        if !supported {
            return Err(capability_denied(
                EXT,
                "no Vulkan queue family supports XCB presentation on this visual",
            ));
        }

        let surf_info = VkXcbSurfaceCreateInfoKHR {
            s_type: VK_STRUCTURE_TYPE_XCB_SURFACE_CREATE_INFO_KHR,
            p_next: ptr::null(),
            flags: 0,
            connection: conn.ptr,
            window: window_id,
        };
        let mut trial_surf: VkSurfaceKHR = 0;
        // SAFETY: `inst_guard.inst`, `conn.ptr`, and `window_id` are valid and alive.
        let s_rc = unsafe { create_xcb(inst_guard.inst, &surf_info, ptr::null(), &mut trial_surf) };
        if s_rc != VK_SUCCESS || trial_surf == 0 {
            return Err(capability_denied(
                EXT,
                format!("vkCreateXcbSurfaceKHR trial probe failed rc={s_rc}"),
            ));
        }
        // SAFETY: `trial_surf` was created on `inst_guard.inst` and is destroyed before `inst_guard` drops.
        unsafe { destroy_surface(inst_guard.inst, trial_surf, ptr::null()) };
        Ok(())
    }

    /// Per-window Vulkan XCB GPU bridge with safety-critical field drop order:
    /// `backend` (`vkDestroySurfaceKHR`) MUST drop strictly before `conn` (`xcb_disconnect`).
    pub(in super::super) struct X11GpuBridge {
        pub(in super::super) backend: forma_render::GpuWindowBackend,
        _conn: XcbNativeConnection,
    }

    impl X11GpuBridge {
        pub(in super::super) fn attach(
            display: Option<&str>,
            window_id: u32,
            visual_id: u32,
            width: u16,
            height: u16,
        ) -> Result<Self, FormaError> {
            let conn = XcbNativeConnection::connect(display)?;
            probe_vulkan_xcb_window(&conn, window_id, visual_id)?;
            let source = forma_render::GpuSurfaceSource::X11Window {
                display_ptr: conn.as_raw_u64(),
                window_id: u64::from(window_id),
            };
            // SAFETY: `conn` is stored inside `X11GpuBridge` strictly after `backend`, guaranteeing
            // `vkDestroySurfaceKHR` executes before `xcb_disconnect`. `window_id` lives in `X11WindowEntry`,
            // and `X11Surface::close()` / `Drop` drop `X11GpuBridge` strictly before sending `DestroyWindow`.
            let backend = unsafe { forma_render::GpuWindowBackend::attach(source, width, height)? };
            Ok(Self {
                backend,
                _conn: conn,
            })
        }
    }
}

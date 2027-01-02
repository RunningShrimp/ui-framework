#![allow(unsafe_code)]
//! Linux-only `unsafe` FFI boundary for X11: lazy `dlopen` of `libxcb.so.1` & `libvulkan.so.1`,
//! exact-ABI `VkSurfaceKHR` trial probe (avoiding `wgpu-hal`'s `.expect()` panic when a driver
//! rejects `vkCreateXcbSurfaceKHR`), and RAII SysV `MIT-SHM` segment management.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;

use forma_kernel::FormaError;
use forma_runtime::capability_denied;

use super::wire::{EXT, invalid_op};

const RTLD_LAZY: c_int = 1;

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    #[cfg(feature = "gpu")]
    fn dlclose(handle: *mut c_void) -> c_int;
}

// SAFETY: caller guarantees `handle` is a valid non-null `dlopen` handle, `name` is NUL-terminated,
// and `T` matches a pointer-sized ELF symbol checked via `size_of::<T>()` below.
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

pub(super) use xim_x11::xim_ffi;
#[cfg(test)]
pub(super) use xim_x11::{ensure_ctype_locale_for_test, exercise_preedit_callbacks_for_test};

#[cfg(feature = "gpu")]
pub(super) use vk_xcb::{GpuAttachError, X11GpuBridge, probe_vulkan_xcb_available};

#[cfg(feature = "gpu")]
mod vk_xcb {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::OnceLock;

    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use super::super::wire::{DlCloseGuard, EXT, invalid_op};
    use super::{RTLD_LAZY, dlclose, dlopen, load_sym};

    /// Classifies Vulkan-XCB attach failures so transient errors remain retryable.
    pub(in super::super) enum GpuAttachError {
        Permanent(FormaError),
        Transient(FormaError),
    }

    impl GpuAttachError {
        pub(in super::super) fn into_parts(self) -> (FormaError, bool) {
            match self {
                Self::Permanent(err) => (err, true),
                Self::Transient(err) => (err, false),
            }
        }
    }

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

    // SAFETY: Loaded C function pointers from shared libraries retained via `into_raw()` on full
    // init success are immutable and thread-safe for the process lifetime.
    unsafe impl Send for X11FfiTable {}
    // SAFETY: Same as Send above; handles are closed via `DlCloseGuard` only on failed init and
    // never unloaded once `X11FfiTable` is returned.
    unsafe impl Sync for X11FfiTable {}

    static FFI_TABLE: OnceLock<Option<X11FfiTable>> = OnceLock::new();

    fn ffi_table() -> Option<&'static X11FfiTable> {
        FFI_TABLE
            .get_or_init(|| {
                // SAFETY: Static NUL-terminated library name with RTLD_LAZY (1); closed by
                // `xcb_guard` on any failure path and retained via `into_raw()` on success.
                let xcb_raw = unsafe { dlopen(c"libxcb.so.1".as_ptr(), RTLD_LAZY) };
                if xcb_raw.is_null() {
                    return None;
                }
                let xcb_guard = DlCloseGuard::new(xcb_raw, |h| {
                    // SAFETY: `h` is a non-null handle from `dlopen` above and no resolved symbol
                    // escapes on the failure path.
                    unsafe {
                        let _ = dlclose(h);
                    }
                });
                // SAFETY: Static NUL-terminated library name with RTLD_LAZY (1); returning `None`
                // drops `xcb_guard`, closing `libxcb.so.1`.
                let vk_raw = unsafe { dlopen(c"libvulkan.so.1".as_ptr(), RTLD_LAZY) };
                if vk_raw.is_null() {
                    return None;
                }
                let vk_guard = DlCloseGuard::new(vk_raw, |h| {
                    // SAFETY: `h` is a non-null handle from `dlopen` above and no resolved symbol
                    // escapes on the failure path.
                    unsafe {
                        let _ = dlclose(h);
                    }
                });
                // SAFETY: `xcb_raw` and `vk_raw` are non-null handles from `dlopen`; symbol names
                // are static C strings. Both guards drop (calling `dlclose` LIFO) on any `?`.
                let table = unsafe {
                    X11FfiTable {
                        xcb_connect: load_sym(xcb_raw, c"xcb_connect")?,
                        xcb_connection_has_error: load_sym(xcb_raw, c"xcb_connection_has_error")?,
                        xcb_disconnect: load_sym(xcb_raw, c"xcb_disconnect")?,
                        vk_enumerate_ext: load_sym(
                            vk_raw,
                            c"vkEnumerateInstanceExtensionProperties",
                        )?,
                        vk_create_instance: load_sym(vk_raw, c"vkCreateInstance")?,
                        vk_destroy_instance: load_sym(vk_raw, c"vkDestroyInstance")?,
                        vk_get_instance_proc_addr: load_sym(vk_raw, c"vkGetInstanceProcAddr")?,
                        vk_enumerate_physical_devices: load_sym(
                            vk_raw,
                            c"vkEnumeratePhysicalDevices",
                        )?,
                        vk_get_qf_props: load_sym(
                            vk_raw,
                            c"vkGetPhysicalDeviceQueueFamilyProperties",
                        )?,
                    }
                };
                // Disarm guards so drivers stay mapped for process lifetime.
                let _ = xcb_guard.into_raw();
                let _ = vk_guard.into_raw();
                Some(table)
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
        pub(super) fn connect(display: Option<&str>) -> Result<Self, GpuAttachError> {
            let table = ffi_table().ok_or_else(|| {
                GpuAttachError::Permanent(capability_denied(
                    EXT,
                    "libxcb.so.1 or libvulkan.so.1 unavailable",
                ))
            })?;
            let display_c = match display {
                Some(d) => Some(CString::new(d).map_err(|_| {
                    GpuAttachError::Permanent(invalid_op("X11 display string contains NUL byte"))
                })?),
                None => None,
            };
            let ptr_arg = display_c.as_ref().map_or(ptr::null(), |s| s.as_ptr());
            let mut screen: c_int = 0;
            // SAFETY: `ptr_arg` is either NULL or a live NUL-terminated C string; `screen` is a valid out-param.
            let raw = unsafe { (table.xcb_connect)(ptr_arg, &mut screen) };
            if raw.is_null() {
                return Err(GpuAttachError::Transient(capability_denied(
                    EXT,
                    "xcb_connect returned null",
                )));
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
                return Err(GpuAttachError::Transient(capability_denied(
                    EXT,
                    format!("xcb_connect failed with error {err}"),
                )));
            }
            if conn.screen < 0 {
                return Err(GpuAttachError::Permanent(capability_denied(
                    EXT,
                    format!("xcb_connect returned negative screen {}", conn.screen),
                )));
            }
            Ok(conn)
        }

        pub(super) fn screen(&self) -> c_int {
            self.screen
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

    /// Checks whether `VK_KHR_surface` + `VK_KHR_xcb_surface` exist and `xcb_connect` succeeds.
    /// Called once during `X11Surface::connect()` to populate initial probe availability.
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

    // SAFETY: caller guarantees `inst` is a live `VkInstance`, `name` is NUL-terminated, and
    // `T` matches a pointer-sized Vulkan function pointer checked via `size_of::<T>()` below.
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
    ) -> Result<(), GpuAttachError> {
        let table = ffi_table().ok_or_else(|| {
            GpuAttachError::Permanent(capability_denied(
                EXT,
                "libxcb.so.1 or libvulkan.so.1 unavailable",
            ))
        })?;
        if !has_required_vk_extensions(table) {
            return Err(GpuAttachError::Permanent(capability_denied(
                EXT,
                "Vulkan instance missing VK_KHR_surface or VK_KHR_xcb_surface",
            )));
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
            return Err(GpuAttachError::Transient(capability_denied(
                EXT,
                format!("vkCreateInstance for XCB probe failed rc={rc}"),
            )));
        }
        let inst_guard = VkInstanceGuard {
            inst,
            destroy: table.vk_destroy_instance,
        };

        let (create_xcb, destroy_surface, xcb_present_support): (
            PfnVkCreateXcbSurfaceKHR,
            PfnVkDestroySurfaceKHR,
            PfnVkGetPhysicalDeviceXcbPresentationSupportKHR,
        ) =
            // SAFETY: `inst_guard.inst` is a live `VkInstance` created above.
            unsafe {
            (
                load_instance_fn(table, inst_guard.inst, c"vkCreateXcbSurfaceKHR").ok_or_else(
                    || {
                        GpuAttachError::Permanent(capability_denied(
                            EXT,
                            "vkCreateXcbSurfaceKHR unavailable",
                        ))
                    },
                )?,
                load_instance_fn(table, inst_guard.inst, c"vkDestroySurfaceKHR").ok_or_else(
                    || {
                        GpuAttachError::Permanent(capability_denied(
                            EXT,
                            "vkDestroySurfaceKHR unavailable",
                        ))
                    },
                )?,
                load_instance_fn(
                    table,
                    inst_guard.inst,
                    c"vkGetPhysicalDeviceXcbPresentationSupportKHR",
                )
                .ok_or_else(|| {
                    GpuAttachError::Permanent(capability_denied(
                        EXT,
                        "vkGetPhysicalDeviceXcbPresentationSupportKHR unavailable",
                    ))
                })?,
            )
        };

        let mut pd_count: u32 = 0;
        // SAFETY: Querying physical device count on a valid instance.
        let pd_rc = unsafe {
            (table.vk_enumerate_physical_devices)(inst_guard.inst, &mut pd_count, ptr::null_mut())
        };
        if pd_rc != VK_SUCCESS || pd_count == 0 {
            return Err(GpuAttachError::Permanent(capability_denied(
                EXT,
                "no Vulkan physical devices available for XCB presentation",
            )));
        }
        let mut pds = vec![ptr::null_mut(); pd_count as usize];
        // SAFETY: `pds` holds `pd_count` writable slots.
        let pd_fill = unsafe {
            (table.vk_enumerate_physical_devices)(inst_guard.inst, &mut pd_count, pds.as_mut_ptr())
        };
        if pd_fill != VK_SUCCESS && pd_fill != VK_INCOMPLETE {
            return Err(GpuAttachError::Transient(capability_denied(
                EXT,
                format!("vkEnumeratePhysicalDevices failed rc={pd_fill}"),
            )));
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
            return Err(GpuAttachError::Permanent(capability_denied(
                EXT,
                "no Vulkan queue family supports XCB presentation on this visual",
            )));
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
            return Err(GpuAttachError::Transient(capability_denied(
                EXT,
                format!("vkCreateXcbSurfaceKHR trial probe failed rc={s_rc}"),
            )));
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
        ) -> Result<Self, GpuAttachError> {
            let conn = XcbNativeConnection::connect(display)?;
            probe_vulkan_xcb_window(&conn, window_id, visual_id)?;
            let source = forma_render::GpuSurfaceSource::X11Window {
                display_ptr: conn.as_raw_u64(),
                window_id: u64::from(window_id),
                screen: conn.screen(),
            };
            // SAFETY: `conn` is stored inside `X11GpuBridge` strictly after `backend`, guaranteeing
            // `vkDestroySurfaceKHR` executes before `xcb_disconnect`. `window_id` lives in `X11WindowEntry`,
            // and `X11Surface::close()` / `Drop` drop `X11GpuBridge` strictly before sending `DestroyWindow`.
            let backend = unsafe {
                forma_render::GpuWindowBackend::attach(source, width, height)
                    .map_err(GpuAttachError::Transient)?
            };
            Ok(Self {
                backend,
                _conn: conn,
            })
        }
    }
}

mod xim_x11 {
    use std::collections::BTreeMap;
    use std::ffi::{CString, c_char, c_int, c_long, c_uint, c_ulong, c_ushort, c_void};
    use std::ptr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};

    use super::super::input::{XimFfi, XimPreeditEvent};
    use super::super::wire::EV_KEY_PRESS;
    use super::{RTLD_LAZY, dlopen, load_sym};

    const LC_CTYPE: c_int = 0; // Linux glibc/musl `__LC_CTYPE`.
    const XIM_PREEDIT_CALLBACKS: c_ulong = 0x0002;
    const XIM_PREEDIT_POSITION: c_ulong = 0x0004;
    const XIM_PREEDIT_NOTHING: c_ulong = 0x0008;
    const XIM_STATUS_NOTHING: c_ulong = 0x0400;

    // SAFETY: Standard POSIX/libc `setlocale(int, const char *)` declaration.
    unsafe extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }

    static LOCALE_INIT: OnceLock<bool> = OnceLock::new();

    /// Initializes `LC_CTYPE` from the process environment exactly once before XIM setup.
    fn ensure_ctype_locale() -> bool {
        *LOCALE_INIT.get_or_init(|| {
            // SAFETY: `LC_CTYPE` (0) and static NUL-terminated empty string `""` instruct libc
            // to load the locale from environment variables; the returned pointer is never freed.
            let res = unsafe { setlocale(LC_CTYPE, c"".as_ptr()) };
            !res.is_null()
        })
    }

    const X_BUFFER_OVERFLOW: c_int = -1;
    const X_LOOKUP_CHARS: c_int = 2;
    const X_LOOKUP_KEYSYM: c_int = 3;
    const X_LOOKUP_BOTH: c_int = 4;
    const MAX_XIM_LOOKUP_BYTES: usize = 4096;

    type PfnXOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type PfnXCloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
    type PfnXSupportsLocale = unsafe extern "C" fn() -> c_int;
    type PfnXSetLocaleModifiers = unsafe extern "C" fn(*const c_char) -> *mut c_char;
    type PfnXOpenIM =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_char, *mut c_char) -> *mut c_void;
    type PfnXCloseIM = unsafe extern "C" fn(*mut c_void) -> c_int;
    type PfnXCreateIC = unsafe extern "C" fn(*mut c_void, ...) -> *mut c_void;
    type PfnXDestroyIC = unsafe extern "C" fn(*mut c_void);
    type PfnXSetICFocus = unsafe extern "C" fn(*mut c_void);
    type PfnXUnsetICFocus = unsafe extern "C" fn(*mut c_void);
    type PfnXSetICValues = unsafe extern "C" fn(*mut c_void, ...) -> *mut c_char;
    type PfnXVaCreateNestedList = unsafe extern "C" fn(c_int, ...) -> *mut c_void;
    type PfnXFree = unsafe extern "C" fn(*mut c_void) -> c_int;
    type PfnXFilterEvent = unsafe extern "C" fn(*mut XEventBuffer, c_ulong) -> c_int;
    type PfnXutf8LookupString = unsafe extern "C" fn(
        *mut c_void,
        *mut XKeyEvent,
        *mut c_char,
        c_int,
        *mut c_ulong,
        *mut c_int,
    ) -> c_int;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct XPoint {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct XimCallback {
        client_data: *mut c_char,
        callback: *mut c_void,
    }

    #[repr(C)]
    union XimTextString {
        multi_byte: *mut c_char,
        wide_char: *mut u32,
    }

    #[repr(C)]
    struct XimText {
        length: c_ushort,
        feedback: *mut c_ulong,
        encoding_is_wchar: c_int,
        string: XimTextString,
    }

    #[repr(C)]
    struct XimPreeditDrawCallbackStruct {
        caret: c_int,
        chg_first: c_int,
        chg_length: c_int,
        text: *mut XimText,
    }

    #[repr(C)]
    struct XimPreeditCaretCallbackStruct {
        position: c_int,
        direction: c_int,
        style: c_int,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum IcPreeditMode {
        Callbacks,
        Position,
        Nothing,
    }

    struct XimCallbackCtx {
        handle: u64,
        window_xid: u32,
    }

    /// Owns a heap-allocated `XimCallbackCtx` via raw pointer so moving the wrapper into
    /// `XimIcEntry` never retags `Box` provenance under Stacked Borrows.
    struct CallbackCtxPtr(*mut XimCallbackCtx);

    impl CallbackCtxPtr {
        fn new(ctx: XimCallbackCtx) -> Self {
            Self(Box::into_raw(Box::new(ctx)))
        }

        fn as_client_data(&self) -> *mut c_char {
            self.0.cast::<c_char>()
        }
    }

    impl Drop for CallbackCtxPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` originated from `Box::into_raw` in `CallbackCtxPtr::new` and
                // `XimIcEntry` drops strictly after `XDestroyIC` completes.
                unsafe {
                    drop(Box::from_raw(self.0));
                }
                self.0 = ptr::null_mut();
            }
        }
    }

    struct XimIcEntry {
        xic: *mut c_void,
        mode: IcPreeditMode,
        _callback_ctx: Option<CallbackCtxPtr>,
    }

    // Separate mutex from `XIM_REGISTRY` so synchronous XIM callbacks triggered inside
    // `XFilterEvent` never deadlock (lock order is strictly `registry -> preedit_events`).
    static PREEDIT_EVENTS: OnceLock<Mutex<BTreeMap<(u64, u32), Vec<XimPreeditEvent>>>> =
        OnceLock::new();

    fn preedit_events() -> &'static Mutex<BTreeMap<(u64, u32), Vec<XimPreeditEvent>>> {
        PREEDIT_EVENTS.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    fn push_preedit_event(handle: u64, window_xid: u32, event: XimPreeditEvent) {
        if let Ok(mut map) = preedit_events().lock() {
            let queue = map.entry((handle, window_xid)).or_default();
            if queue.len() >= 128 {
                let _ = queue.remove(0);
            }
            queue.push(event);
        }
    }

    // SAFETY: Caller guarantees `client_data` points to a live `XimCallbackCtx` owned by `XimIcEntry`
    // that outlives the `XIC` calling this callback.
    unsafe fn read_callback_ctx(client_data: *mut c_char) -> Option<(u64, u32)> {
        if client_data.is_null() {
            return None;
        }
        // SAFETY: `client_data` was created from `Box<XimCallbackCtx>` and stays pinned until after
        // `XDestroyIC` returns.
        let ctx = unsafe { &*client_data.cast::<XimCallbackCtx>() };
        Some((ctx.handle, ctx.window_xid))
    }

    // SAFETY: Caller guarantees `text` is a valid non-null `XIMText` pointer for the callback duration.
    unsafe fn decode_xim_text(text: *const XimText) -> Option<String> {
        // SAFETY: Pointer checked non-null by caller.
        let xtext = unsafe { &*text };
        let len = usize::from(xtext.length);
        if len == 0 {
            return Some(String::new());
        }
        if xtext.encoding_is_wchar != 0 {
            // SAFETY: `encoding_is_wchar != 0` selects the `wide_char` union variant.
            let wc_ptr = unsafe { xtext.string.wide_char };
            if wc_ptr.is_null() {
                return None;
            }
            let count = len.min(MAX_XIM_LOOKUP_BYTES);
            let mut out = String::new();
            for i in 0..count {
                // SAFETY: `wc_ptr` holds at least `len` `wchar_t` (32-bit on Linux) scalars.
                let code = unsafe { ptr::read(wc_ptr.add(i)) };
                if let Some(ch) = char::from_u32(code) {
                    out.push(ch);
                }
            }
            return Some(out);
        }
        // SAFETY: `encoding_is_wchar == 0` selects the `multi_byte` union variant.
        let mb_ptr = unsafe { xtext.string.multi_byte };
        if mb_ptr.is_null() {
            return None;
        }
        // XIM `multi_byte` strings in UTF-8 locales are NUL-terminated while `length` may count
        // characters rather than bytes; scan with a hard bound to avoid over-reading.
        let mut bytes = Vec::new();
        for i in 0..MAX_XIM_LOOKUP_BYTES {
            // SAFETY: Scanning NUL-terminated C string bounded by `MAX_XIM_LOOKUP_BYTES`.
            let b = unsafe { ptr::read(mb_ptr.add(i).cast::<u8>()) };
            if b == 0 {
                break;
            }
            bytes.push(b);
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    // SAFETY: Invoked by Xlib with the pinned `client_data` pointer owned by `XimIcEntry`.
    unsafe extern "C" fn preedit_start_cb(
        _xic: *mut c_void,
        client_data: *mut c_char,
        _call_data: *mut c_void,
    ) -> c_int {
        // SAFETY: Xlib forwards the `client_data` registered in `XIMCallback`.
        if let Some((handle, wid)) = unsafe { read_callback_ctx(client_data) } {
            push_preedit_event(handle, wid, XimPreeditEvent::Started);
        }
        -1 // Unlimited preedit length.
    }

    // SAFETY: Invoked by Xlib with the pinned `client_data` pointer owned by `XimIcEntry`.
    unsafe extern "C" fn preedit_done_cb(
        _xic: *mut c_void,
        client_data: *mut c_char,
        _call_data: *mut c_void,
    ) {
        // SAFETY: Xlib forwards the `client_data` registered in `XIMCallback`.
        if let Some((handle, wid)) = unsafe { read_callback_ctx(client_data) } {
            push_preedit_event(handle, wid, XimPreeditEvent::Done);
        }
    }

    // SAFETY: Invoked by Xlib with pinned `client_data` and a `XIMPreeditDrawCallbackStruct*` (or null).
    unsafe extern "C" fn preedit_draw_cb(
        _xic: *mut c_void,
        client_data: *mut c_char,
        call_data: *mut c_void,
    ) {
        // SAFETY: Xlib passes a valid `XIMPreeditDrawCallbackStruct*` in `call_data`.
        let Some((handle, wid)) = (unsafe { read_callback_ctx(client_data) }) else {
            return;
        };
        if call_data.is_null() {
            return;
        }
        // SAFETY: `call_data` checked non-null and matches Xlib's `XIMPreeditDrawCallbackStruct`.
        let draw = unsafe { &*call_data.cast::<XimPreeditDrawCallbackStruct>() };
        let text = if draw.text.is_null() {
            None
        } else {
            // SAFETY: `draw.text` checked non-null above.
            unsafe { decode_xim_text(draw.text) }
        };
        push_preedit_event(
            handle,
            wid,
            XimPreeditEvent::Draw {
                chg_first: draw.chg_first,
                chg_length: draw.chg_length,
                text,
                caret: draw.caret,
            },
        );
    }

    // SAFETY: Invoked by Xlib with pinned `client_data` and a `XIMPreeditCaretCallbackStruct*` (or null).
    unsafe extern "C" fn preedit_caret_cb(
        _xic: *mut c_void,
        client_data: *mut c_char,
        call_data: *mut c_void,
    ) {
        // SAFETY: Xlib forwards `client_data` and a valid `XIMPreeditCaretCallbackStruct*`.
        let Some((handle, wid)) = (unsafe { read_callback_ctx(client_data) }) else {
            return;
        };
        if call_data.is_null() {
            return;
        }
        // SAFETY: `call_data` checked non-null above.
        let caret = unsafe { &*call_data.cast::<XimPreeditCaretCallbackStruct>() };
        push_preedit_event(
            handle,
            wid,
            XimPreeditEvent::Caret {
                position: caret.position,
            },
        );
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct XKeyEvent {
        type_: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut c_void,
        window: c_ulong,
        root: c_ulong,
        subwindow: c_ulong,
        time: c_ulong,
        x: c_int,
        y: c_int,
        x_root: c_int,
        y_root: c_int,
        state: c_uint,
        keycode: c_uint,
        same_screen: c_int,
    }

    #[repr(C)]
    union XEventBuffer {
        key: XKeyEvent,
        pad: [c_long; 24],
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(std::mem::size_of::<XKeyEvent>() == 96);
    const _: () = assert!(std::mem::size_of::<XEventBuffer>() >= 192);
    const _: () = assert!(std::mem::size_of::<u32>() == 4);

    struct XlibXimTable {
        open_display: PfnXOpenDisplay,
        close_display: PfnXCloseDisplay,
        supports_locale: PfnXSupportsLocale,
        set_locale_modifiers: PfnXSetLocaleModifiers,
        open_im: PfnXOpenIM,
        close_im: PfnXCloseIM,
        create_ic: PfnXCreateIC,
        destroy_ic: PfnXDestroyIC,
        set_ic_focus: PfnXSetICFocus,
        unset_ic_focus: PfnXUnsetICFocus,
        set_ic_values: PfnXSetICValues,
        va_create_nested_list: PfnXVaCreateNestedList,
        xfree: PfnXFree,
        filter_event: PfnXFilterEvent,
        utf8_lookup_string: PfnXutf8LookupString,
    }

    // SAFETY: Function pointers from permanently mapped `libX11.so.6` are immutable and thread-safe.
    unsafe impl Send for XlibXimTable {}
    // SAFETY: Same as Send; library handle is intentionally never `dlclose`d.
    unsafe impl Sync for XlibXimTable {}

    static XIM_TABLE: OnceLock<Option<XlibXimTable>> = OnceLock::new();

    fn xim_table() -> Option<&'static XlibXimTable> {
        XIM_TABLE
            .get_or_init(|| {
                // SAFETY: Static NUL-terminated library name with RTLD_LAZY; never dlclosed so Xlib
                // exit handlers stay valid for process lifetime.
                let lib = unsafe { dlopen(c"libX11.so.6".as_ptr(), RTLD_LAZY) };
                if lib.is_null() {
                    return None;
                }
                // SAFETY: `lib` is non-null from `dlopen`; all symbol names are static C strings.
                unsafe {
                    Some(XlibXimTable {
                        open_display: load_sym(lib, c"XOpenDisplay")?,
                        close_display: load_sym(lib, c"XCloseDisplay")?,
                        supports_locale: load_sym(lib, c"XSupportsLocale")?,
                        set_locale_modifiers: load_sym(lib, c"XSetLocaleModifiers")?,
                        open_im: load_sym(lib, c"XOpenIM")?,
                        close_im: load_sym(lib, c"XCloseIM")?,
                        create_ic: load_sym(lib, c"XCreateIC")?,
                        destroy_ic: load_sym(lib, c"XDestroyIC")?,
                        set_ic_focus: load_sym(lib, c"XSetICFocus")?,
                        unset_ic_focus: load_sym(lib, c"XUnsetICFocus")?,
                        set_ic_values: load_sym(lib, c"XSetICValues")?,
                        va_create_nested_list: load_sym(lib, c"XVaCreateNestedList")?,
                        xfree: load_sym(lib, c"XFree")?,
                        filter_event: load_sym(lib, c"XFilterEvent")?,
                        utf8_lookup_string: load_sym(lib, c"Xutf8LookupString")?,
                    })
                }
            })
            .as_ref()
    }

    struct XimNativeHandle {
        ics: BTreeMap<u32, XimIcEntry>,
        xim: *mut c_void,
        display: *mut c_void,
        token: u64,
    }

    // SAFETY: `XimNativeHandle` exclusively owns its dedicated `Display*`, `XIM`, and child `XIC`s;
    // all accesses are serialized behind the registry `Mutex`.
    unsafe impl Send for XimNativeHandle {}

    impl Drop for XimNativeHandle {
        fn drop(&mut self) {
            let Some(tbl) = xim_table() else {
                return;
            };
            // Strict teardown order: XDestroyIC -> free callback ctx -> XCloseIM -> XCloseDisplay.
            for (wid, ic) in std::mem::take(&mut self.ics) {
                if !ic.xic.is_null() {
                    // SAFETY: `ic.xic` is live on `self.xim` and destroyed before `ic._callback_ctx`
                    // drops and before `XCloseIM`.
                    unsafe { (tbl.destroy_ic)(ic.xic) };
                }
                if let Ok(mut ev_map) = preedit_events().lock() {
                    ev_map.remove(&(self.token, wid));
                }
            }
            if !self.xim.is_null() {
                // SAFETY: All child `XIC`s were destroyed above; `self.xim` closes before `self.display`.
                unsafe { (tbl.close_im)(self.xim) };
                self.xim = ptr::null_mut();
            }
            if !self.display.is_null() {
                // SAFETY: `self.xim` was closed above; `self.display` is exclusively owned.
                unsafe { (tbl.close_display)(self.display) };
                self.display = ptr::null_mut();
            }
        }
    }

    static NEXT_XIM_TOKEN: AtomicU64 = AtomicU64::new(1);
    static XIM_REGISTRY: OnceLock<Mutex<BTreeMap<u64, XimNativeHandle>>> = OnceLock::new();

    fn registry() -> &'static Mutex<BTreeMap<u64, XimNativeHandle>> {
        XIM_REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    fn build_x_event_buffer(
        display: *mut c_void,
        window_xid: u32,
        root_xid: u32,
        pkt: &[u8; 32],
    ) -> XEventBuffer {
        let mut ev = XEventBuffer { pad: [0; 24] };
        ev.key = XKeyEvent {
            type_: c_int::from(pkt[0] & 0x7F),
            serial: c_ulong::from(u16::from_le_bytes([pkt[2], pkt[3]])),
            send_event: c_int::from((pkt[0] & 0x80) != 0),
            display,
            window: c_ulong::from(window_xid),
            root: c_ulong::from(root_xid),
            subwindow: c_ulong::from(u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]])),
            time: c_ulong::from(u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]])),
            x: c_int::from(i16::from_le_bytes([pkt[24], pkt[25]])),
            y: c_int::from(i16::from_le_bytes([pkt[26], pkt[27]])),
            x_root: c_int::from(i16::from_le_bytes([pkt[20], pkt[21]])),
            y_root: c_int::from(i16::from_le_bytes([pkt[22], pkt[23]])),
            state: c_uint::from(u16::from_le_bytes([pkt[28], pkt[29]])),
            keycode: c_uint::from(pkt[1]),
            same_screen: c_int::from(pkt[30] != 0),
        };
        ev
    }

    fn xim_open_im(display: Option<&str>) -> u64 {
        let _ = ensure_ctype_locale();
        let Some(tbl) = xim_table() else {
            return 0;
        };
        let disp_c = match display {
            Some(d) => match CString::new(d.trim_start()) {
                Ok(c) => Some(c),
                Err(_) => return 0,
            },
            None => None,
        };
        let disp_ptr = disp_c.as_ref().map_or(ptr::null(), |s| s.as_ptr());
        // SAFETY: `disp_ptr` is NULL or a live NUL-terminated C string.
        let display_raw = unsafe { (tbl.open_display)(disp_ptr) };
        if display_raw.is_null() {
            return 0;
        }
        // SAFETY: Locale helper calls take no invalid pointers; empty modifier uses environment default.
        unsafe {
            if (tbl.supports_locale)() != 0 {
                let _ = (tbl.set_locale_modifiers)(c"".as_ptr());
            }
        }
        // SAFETY: `display_raw` is a live `Display*` opened above.
        let xim = unsafe {
            (tbl.open_im)(
                display_raw,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if xim.is_null() {
            // SAFETY: Close `display_raw` immediately when `XOpenIM` fails so no connection leaks.
            unsafe { (tbl.close_display)(display_raw) };
            return 0;
        }
        let token = NEXT_XIM_TOKEN.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut map) = registry().lock() {
            map.insert(
                token,
                XimNativeHandle {
                    ics: BTreeMap::new(),
                    xim,
                    display: display_raw,
                    token,
                },
            );
            token
        } else {
            // SAFETY: Lock poisoned before storing handle; tear down in reverse creation order.
            unsafe {
                let _ = (tbl.close_im)(xim);
                let _ = (tbl.close_display)(display_raw);
            }
            0
        }
    }

    fn xim_close_im(handle: u64) {
        if handle == 0 {
            return;
        }
        if let Ok(mut map) = registry().lock() {
            let _ = map.remove(&handle);
        }
    }

    fn xim_create_ic(handle: u64, window_xid: u32) -> bool {
        let Some(tbl) = xim_table() else {
            return false;
        };
        let Ok(mut map) = registry().lock() else {
            return false;
        };
        let Some(entry) = map.get_mut(&handle) else {
            return false;
        };
        let wid_ul = c_ulong::from(window_xid);

        // 1. Prefer `XIMPreeditCallbacks` so preedit updates drive FormaUI inline IME directly.
        let cb_ctx = CallbackCtxPtr::new(XimCallbackCtx { handle, window_xid });
        let client_data = cb_ctx.as_client_data();
        let cb_start = XimCallback {
            client_data,
            callback: preedit_start_cb as *const () as *mut c_void,
        };
        let cb_done = XimCallback {
            client_data,
            callback: preedit_done_cb as *const () as *mut c_void,
        };
        let cb_draw = XimCallback {
            client_data,
            callback: preedit_draw_cb as *const () as *mut c_void,
        };
        let cb_caret = XimCallback {
            client_data,
            callback: preedit_caret_cb as *const () as *mut c_void,
        };
        let style_cb: c_ulong = XIM_PREEDIT_CALLBACKS | XIM_STATUS_NOTHING;
        // SAFETY: All attribute names are static NUL-terminated strings; callback structs stay live
        // across `XCreateIC`; `client_data` points into pinned `cb_ctx` retained in `XimIcEntry`
        // until after `XDestroyIC`; `nested_cb` is freed via `XFree`.
        let (xic_cb, nested_cb) = unsafe {
            let nested = (tbl.va_create_nested_list)(
                0,
                c"preeditStartCallback".as_ptr(),
                &cb_start as *const XimCallback,
                c"preeditDoneCallback".as_ptr(),
                &cb_done as *const XimCallback,
                c"preeditDrawCallback".as_ptr(),
                &cb_draw as *const XimCallback,
                c"preeditCaretCallback".as_ptr(),
                &cb_caret as *const XimCallback,
                ptr::null::<c_void>(),
            );
            let xic = if !nested.is_null() {
                (tbl.create_ic)(
                    entry.xim,
                    c"inputStyle".as_ptr(),
                    style_cb,
                    c"clientWindow".as_ptr(),
                    wid_ul,
                    c"focusWindow".as_ptr(),
                    wid_ul,
                    c"preeditAttributes".as_ptr(),
                    nested,
                    ptr::null::<c_void>(),
                )
            } else {
                ptr::null_mut()
            };
            (xic, nested)
        };
        if !nested_cb.is_null() {
            // SAFETY: `nested_cb` was allocated by `XVaCreateNestedList` above.
            unsafe { (tbl.xfree)(nested_cb) };
        }
        let ic_entry = if !xic_cb.is_null() {
            XimIcEntry {
                xic: xic_cb,
                mode: IcPreeditMode::Callbacks,
                _callback_ctx: Some(cb_ctx),
            }
        } else {
            // 2. Fall back to `XIMPreeditPosition` (spotLocation) if IM declines callbacks.
            let style_pos: c_ulong = XIM_PREEDIT_POSITION | XIM_STATUS_NOTHING;
            let spot = XPoint { x: 0, y: 0 };
            // SAFETY: All attribute names are static NUL-terminated strings; `spot` lives across
            // the call; variadic sentinel is `ptr::null::<c_void>()` and `nested` is freed via `XFree`.
            let (xic_pos, nested) = unsafe {
                let nested = (tbl.va_create_nested_list)(
                    0,
                    c"spotLocation".as_ptr(),
                    &spot as *const XPoint,
                    ptr::null::<c_void>(),
                );
                let xic = if !nested.is_null() {
                    (tbl.create_ic)(
                        entry.xim,
                        c"inputStyle".as_ptr(),
                        style_pos,
                        c"clientWindow".as_ptr(),
                        wid_ul,
                        c"focusWindow".as_ptr(),
                        wid_ul,
                        c"preeditAttributes".as_ptr(),
                        nested,
                        ptr::null::<c_void>(),
                    )
                } else {
                    ptr::null_mut()
                };
                (xic, nested)
            };
            if !nested.is_null() {
                // SAFETY: `nested` was allocated by `XVaCreateNestedList` above.
                unsafe { (tbl.xfree)(nested) };
            }
            if !xic_pos.is_null() {
                XimIcEntry {
                    xic: xic_pos,
                    mode: IcPreeditMode::Position,
                    _callback_ctx: None,
                }
            } else {
                // 3. Final fallback to `XIMPreeditNothing`.
                let style_nothing: c_ulong = XIM_PREEDIT_NOTHING | XIM_STATUS_NOTHING;
                // SAFETY: `c_ulong` width args terminated by `ptr::null::<c_void>()`.
                let xic_fb = unsafe {
                    (tbl.create_ic)(
                        entry.xim,
                        c"inputStyle".as_ptr(),
                        style_nothing,
                        c"clientWindow".as_ptr(),
                        wid_ul,
                        c"focusWindow".as_ptr(),
                        wid_ul,
                        ptr::null::<c_void>(),
                    )
                };
                if xic_fb.is_null() {
                    return false;
                }
                XimIcEntry {
                    xic: xic_fb,
                    mode: IcPreeditMode::Nothing,
                    _callback_ctx: None,
                }
            }
        };
        if let Some(old) = entry.ics.insert(window_xid, ic_entry)
            && !old.xic.is_null()
        {
            // SAFETY: Destroy prior IC before dropping its `_callback_ctx`.
            unsafe { (tbl.destroy_ic)(old.xic) };
        }
        true
    }

    fn xim_destroy_ic(handle: u64, window_xid: u32) {
        let Some(tbl) = xim_table() else {
            return;
        };
        let Ok(mut map) = registry().lock() else {
            return;
        };
        if let Some(entry) = map.get_mut(&handle)
            && let Some(old) = entry.ics.remove(&window_xid)
            && !old.xic.is_null()
        {
            // SAFETY: `old.xic` is removed from map and destroyed strictly before `old._callback_ctx` drops.
            unsafe { (tbl.destroy_ic)(old.xic) };
        }
        if let Ok(mut ev_map) = preedit_events().lock() {
            ev_map.remove(&(handle, window_xid));
        }
    }

    fn xim_set_ic_focus(handle: u64, window_xid: u32) {
        let Some(tbl) = xim_table() else {
            return;
        };
        let Ok(map) = registry().lock() else {
            return;
        };
        if let Some(entry) = map.get(&handle)
            && let Some(ic) = entry.ics.get(&window_xid)
            && !ic.xic.is_null()
        {
            // SAFETY: `ic.xic` is live while `map` mutex is held.
            unsafe { (tbl.set_ic_focus)(ic.xic) };
        }
    }

    fn xim_unset_ic_focus(handle: u64, window_xid: u32) {
        let Some(tbl) = xim_table() else {
            return;
        };
        let Ok(map) = registry().lock() else {
            return;
        };
        if let Some(entry) = map.get(&handle)
            && let Some(ic) = entry.ics.get(&window_xid)
            && !ic.xic.is_null()
        {
            // SAFETY: `ic.xic` is live while `map` mutex is held.
            unsafe { (tbl.unset_ic_focus)(ic.xic) };
        }
    }

    fn xim_set_ic_spot(handle: u64, window_xid: u32, x: i16, y: i16) -> bool {
        let Some(tbl) = xim_table() else {
            return false;
        };
        let Ok(map) = registry().lock() else {
            return false;
        };
        let Some(entry) = map.get(&handle) else {
            return false;
        };
        let Some(ic) = entry.ics.get(&window_xid) else {
            return false;
        };
        if ic.mode != IcPreeditMode::Position || ic.xic.is_null() {
            return false;
        }
        let spot = XPoint { x, y };
        // SAFETY: `nested` is freed via `XFree` below, any non-null failed-arg string returned by
        // `XSetICValues` is freed via `XFree`, and all variadic lists terminate with `ptr::null::<c_void>()`.
        unsafe {
            let nested = (tbl.va_create_nested_list)(
                0,
                c"spotLocation".as_ptr(),
                &spot as *const XPoint,
                ptr::null::<c_void>(),
            );
            if nested.is_null() {
                return false;
            }
            let err = (tbl.set_ic_values)(
                ic.xic,
                c"preeditAttributes".as_ptr(),
                nested,
                ptr::null::<c_void>(),
            );
            (tbl.xfree)(nested);
            if !err.is_null() {
                (tbl.xfree)(err.cast());
                return false;
            }
        }
        true
    }

    fn xim_filter_event(handle: u64, window_xid: u32, root_xid: u32, pkt: &[u8; 32]) -> bool {
        let Some(tbl) = xim_table() else {
            return false;
        };
        let Ok(map) = registry().lock() else {
            return false;
        };
        let Some(entry) = map.get(&handle) else {
            return false;
        };
        if !entry.ics.contains_key(&window_xid) {
            return false;
        }
        let mut ev = build_x_event_buffer(entry.display, window_xid, root_xid, pkt);
        // SAFETY: `ev` is a zero-padded 192-byte `XEventBuffer` union with populated `XKeyEvent`
        // (`display`, `type_`, `same_screen`); `XFilterEvent` reads within union bounds.
        unsafe { (tbl.filter_event)(&mut ev, c_ulong::from(window_xid)) != 0 }
    }

    fn xim_lookup_utf8(
        handle: u64,
        window_xid: u32,
        root_xid: u32,
        pkt: &[u8; 32],
    ) -> Option<(Option<u32>, Option<String>)> {
        if (pkt[0] & 0x7F) != EV_KEY_PRESS {
            return None;
        }
        let tbl = xim_table()?;
        let map = registry().lock().ok()?;
        let entry = map.get(&handle)?;
        let ic = entry.ics.get(&window_xid)?;
        if ic.xic.is_null() {
            return None;
        }
        let mut ev = build_x_event_buffer(entry.display, window_xid, root_xid, pkt);
        let mut stack_buf = [0u8; 256];
        let mut keysym: c_ulong = 0;
        let mut status: c_int = 0;
        // SAFETY: `ev.key` is fully populated (`display`, `type_`, `same_screen`), `stack_buf` is
        // 256 writable bytes, and out-params `keysym`/`status` are valid stack slots.
        let len = unsafe {
            (tbl.utf8_lookup_string)(
                ic.xic,
                &mut ev.key,
                stack_buf.as_mut_ptr().cast(),
                stack_buf.len() as c_int,
                &mut keysym,
                &mut status,
            )
        };
        let mut owned_buf: Option<Vec<u8>> = None;
        let (final_len, final_status, final_ks) = if status == X_BUFFER_OVERFLOW {
            let need = usize::try_from(len).ok()?;
            if need == 0 || need > MAX_XIM_LOOKUP_BYTES {
                return None;
            }
            let mut heap_buf = vec![0u8; need];
            let mut ks2: c_ulong = 0;
            let mut st2: c_int = 0;
            // SAFETY: `heap_buf` holds exact `need <= MAX_XIM_LOOKUP_BYTES` writable bytes.
            let len2 = unsafe {
                (tbl.utf8_lookup_string)(
                    ic.xic,
                    &mut ev.key,
                    heap_buf.as_mut_ptr().cast(),
                    heap_buf.len() as c_int,
                    &mut ks2,
                    &mut st2,
                )
            };
            owned_buf = Some(heap_buf);
            (len2, st2, ks2)
        } else {
            (len, status, keysym)
        };
        let ks_out = if (final_status == X_LOOKUP_KEYSYM || final_status == X_LOOKUP_BOTH)
            && final_ks != 0
        {
            u32::try_from(final_ks).ok()
        } else {
            None
        };
        let text_out =
            if (final_status == X_LOOKUP_CHARS || final_status == X_LOOKUP_BOTH) && final_len > 0 {
                let slice = owned_buf.as_deref().unwrap_or(&stack_buf);
                let n = usize::try_from(final_len).ok()?;
                if n <= slice.len() {
                    std::str::from_utf8(&slice[..n])
                        .ok()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                } else {
                    None
                }
            } else {
                None
            };
        Some((ks_out, text_out))
    }

    fn xim_drain_preedit(handle: u64, window_xid: u32) -> Vec<XimPreeditEvent> {
        let Ok(mut map) = preedit_events().lock() else {
            return Vec::new();
        };
        map.remove(&(handle, window_xid)).unwrap_or_default()
    }

    pub(in super::super) fn xim_ffi() -> XimFfi {
        XimFfi {
            open_im: xim_open_im,
            close_im: xim_close_im,
            create_ic: xim_create_ic,
            destroy_ic: xim_destroy_ic,
            set_ic_focus: xim_set_ic_focus,
            unset_ic_focus: xim_unset_ic_focus,
            set_ic_spot: xim_set_ic_spot,
            filter_event: xim_filter_event,
            lookup_utf8: xim_lookup_utf8,
            drain_preedit: xim_drain_preedit,
        }
    }

    #[cfg(test)]
    pub(in super::super) fn ensure_ctype_locale_for_test() -> bool {
        ensure_ctype_locale()
    }

    #[cfg(test)]
    pub(in super::super) fn exercise_preedit_callbacks_for_test() -> Vec<String> {
        use super::super::input::XimPreeditBuffer;

        let handle = 0xFFFF_0001u64;
        let wid = 0xDEAD_BEEFu32;
        let ctx = CallbackCtxPtr::new(XimCallbackCtx {
            handle,
            window_xid: wid,
        });
        let client_data = ctx.as_client_data();
        let mut mb_bytes = b"\xE4\xBD\xA0\xE5\xA5\xBD\0".to_vec(); // "你好\0"
        let mut wc_chars: Vec<u32> = vec!['世' as u32, '界' as u32];
        let mut xtext_mb = XimText {
            length: 2, // char count (smaller than UTF-8 byte length 6)
            feedback: ptr::null_mut(),
            encoding_is_wchar: 0,
            string: XimTextString {
                multi_byte: mb_bytes.as_mut_ptr().cast(),
            },
        };
        let mut xtext_wc = XimText {
            length: 2,
            feedback: ptr::null_mut(),
            encoding_is_wchar: 1,
            string: XimTextString {
                wide_char: wc_chars.as_mut_ptr(),
            },
        };
        let mut draw1 = XimPreeditDrawCallbackStruct {
            caret: 2,
            chg_first: 0,
            chg_length: 0,
            text: &mut xtext_mb,
        };
        let mut draw2 = XimPreeditDrawCallbackStruct {
            caret: 3,
            chg_first: 1,
            chg_length: 1,
            text: &mut xtext_wc,
        };
        let mut draw3 = XimPreeditDrawCallbackStruct {
            caret: 1,
            chg_first: 1,
            chg_length: 2,
            text: ptr::null_mut(),
        };
        // SAFETY: All local structs, buffers, and `ctx` remain live across callback invocations.
        unsafe {
            let max_len = preedit_start_cb(ptr::null_mut(), client_data, ptr::null_mut());
            assert_eq!(max_len, -1);
            preedit_draw_cb(
                ptr::null_mut(),
                client_data,
                (&mut draw1 as *mut XimPreeditDrawCallbackStruct).cast(),
            );
            preedit_draw_cb(
                ptr::null_mut(),
                client_data,
                (&mut draw2 as *mut XimPreeditDrawCallbackStruct).cast(),
            );
            preedit_draw_cb(
                ptr::null_mut(),
                client_data,
                (&mut draw3 as *mut XimPreeditDrawCallbackStruct).cast(),
            );
            preedit_done_cb(ptr::null_mut(), client_data, ptr::null_mut());
        }
        let mut buf = XimPreeditBuffer::default();
        let mut trace = Vec::new();
        for ev in xim_drain_preedit(handle, wid) {
            match ev {
                XimPreeditEvent::Started => {
                    let _ = buf.apply(XimPreeditEvent::Started);
                    trace.push("start".to_owned());
                }
                XimPreeditEvent::Done => {
                    let _ = buf.apply(XimPreeditEvent::Done);
                    trace.push("done".to_owned());
                }
                other => {
                    if let Some(s) = buf.apply(other) {
                        trace.push(format!("draw:{s}:{}", buf.caret()));
                    }
                }
            }
        }
        trace
    }
}

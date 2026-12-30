//! SurfaceView/Choreographer JNI host (Wave 26B3): real adaptive mobile `forma-workbench` v2
//! running on Android 15 via `com.formaui.e2e.FormaActivity` + `FormaSurfaceView`.
//!
//! Exports `Java_com_formaui_e2e_FormaSurfaceView_native*` using a minimal `JNIEnv`
//! function-table wrapper (indices verified directly against NDK 27.2 `jni.h`, zero extra
//! crate dependencies). Every JNI entrypoint is guarded by `catch_unwind` and rejects null
//! pointers, non-finite floats, and oversized strings cleanly.
//!
//! Preserves all `FORMA_E2E` logcat markers (`e2e_boot ready`, `e2e_state`, `e2e_action`,
//! `e2e_ax_json`, `e2e_input`, `e2e_motion`) required by `scripts/check-android-run.sh`.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::{CString, c_char, c_int};
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use forma_design::{Platform, SafeAreaInsets};
use forma_kernel::{
    AccessKitTreeUpdate, ColorScheme, ContrastMode, FormaError, NodeId, TreeUpdate,
};
use forma_platform::android::{
    AndroidEnvironmentEvent, AndroidSafeInsets, AndroidSurface, LifecycleAction,
    WindowLifecycleState, window_handle_from_raw,
};
use forma_runtime::native::{NativeEvent, input_event};
use forma_runtime::{
    AxAction, EngineInput, ImeEvent, PresentFrame, PresentTarget, Surface, WindowId, WindowSpec,
};
use forma_workbench::{UseCaseCatalog, WorkbenchApp};

/// Automatic finish timeout (leaves plenty of time for multi-tab adb captures).
const E2E_DURATION: Duration = Duration::from_secs(90);
/// Target logical render width (height is derived from physical display aspect ratio).
const TARGET_RENDER_WIDTH: u32 = 540;
/// Periodic re-present interval so the compositor stays fresh without spinning CPU.
const HEARTBEAT_PRESENT_INTERVAL: Duration = Duration::from_millis(500);
/// Chunk size for single-line logcat JSON dumps (well under Android's ~4 KiB limit).
const AX_CHUNK_BYTES: usize = 1200;
/// Android `AccessibilityNodeInfo.ACTION_CLICK`.
const AX_ACTION_CLICK: i32 = 16;
/// Android `AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS`.
const AX_ACTION_ACCESSIBILITY_FOCUS: i32 = 64;

/// Key interactive actions whose live physical screen centers are emitted on screen changes.
const TRACKED_ACTIONS: &[&str] = &[
    "mobile:0",
    "mobile:1",
    "mobile:2",
    "mobile:3",
    "case:buttons-variants",
    "case:ergonomic-form-card",
    "knob:bool:cloud_sync",
    "knob:enum:section:0",
    "knob:enum:section:1",
    "knob:enum:section:2",
    "theme:light",
    "theme:dark",
    "theme:high-contrast",
    "brand:native",
    "brand:brand",
    "brand:dtcg",
    "brand:custom",
    "wb:theme",
    "wb:brand",
    "wb:palette",
    "wb:reset_knobs",
];

/// Minimal NDK `libandroid` bindings used by the JNI host.
mod ndk {
    use std::ffi::{c_int, c_void};

    use super::jni::JNIEnv;

    /// Opaque handle: `ANativeWindow`.
    pub type ANativeWindow = c_void;

    #[cfg_attr(target_os = "android", link(name = "android"))]
    unsafe extern "C" {
        /// Acquire an `ANativeWindow*` reference from a Java `android.view.Surface`.
        pub fn ANativeWindow_fromSurface(
            env: *mut JNIEnv,
            surface: *mut c_void,
        ) -> *mut ANativeWindow;
        /// Release an `ANativeWindow*` reference.
        pub fn ANativeWindow_release(window: *mut ANativeWindow);
        /// Window pixel width.
        pub fn ANativeWindow_getWidth(window: *const ANativeWindow) -> c_int;
        /// Window pixel height.
        pub fn ANativeWindow_getHeight(window: *const ANativeWindow) -> c_int;
    }
}

/// RAII guard that releases an `ANativeWindow*` acquired from `ANativeWindow_fromSurface`.
struct NativeWindowGuard(*mut ndk::ANativeWindow);

impl NativeWindowGuard {
    /// Wrap a non-null `ANativeWindow*` reference owned by the caller.
    ///
    /// # Safety
    /// If non-null, `raw` must hold a live reference from `ANativeWindow_fromSurface`
    /// that no other owner will release.
    unsafe fn new(raw: *mut ndk::ANativeWindow) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }

    /// Borrow the guarded pointer without transferring ownership.
    fn as_ptr(&self) -> *mut ndk::ANativeWindow {
        self.0
    }
}

impl Drop for NativeWindowGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: constructor guarantees `self.0` owns one `ANativeWindow` reference.
            unsafe { ndk::ANativeWindow_release(self.0) };
        }
    }
}

/// Minimal zero-dependency JNI vtable helpers.
///
/// Every index below was verified against NDK 27.2
/// `toolchains/llvm/prebuilt/darwin-x86_64/sysroot/usr/include/jni.h` (`struct JNINativeInterface`).
mod jni {
    use std::ffi::{c_char, c_void};
    use std::ptr;

    /// Opaque `JNIEnv` pointer value (`const struct JNINativeInterface*`).
    pub type JNIEnv = *const *const c_void;
    pub type JObject = *mut c_void;
    pub type JClass = *mut c_void;
    pub type JString = *mut c_void;
    pub type JObjectArray = *mut c_void;
    pub type JSize = i32;
    pub type JBoolean = u8;
    pub type JChar = u16;

    const IDX_FIND_CLASS: usize = 6;
    const IDX_EXCEPTION_CLEAR: usize = 17;
    const IDX_DELETE_LOCAL_REF: usize = 23;
    const IDX_NEW_STRING: usize = 163;
    const IDX_GET_STRING_LENGTH: usize = 164;
    const IDX_GET_STRING_CHARS: usize = 165;
    const IDX_RELEASE_STRING_CHARS: usize = 166;
    const IDX_NEW_OBJECT_ARRAY: usize = 172;
    const IDX_SET_OBJECT_ARRAY_ELEMENT: usize = 174;
    const IDX_EXCEPTION_CHECK: usize = 228;

    /// # Safety
    /// `env` must be a valid JNI environment pointer for the current thread and `idx` must
    /// match the `JNINativeInterface` slot for the target signature.
    unsafe fn slot(env: *mut JNIEnv, idx: usize) -> Option<*const c_void> {
        if env.is_null() {
            return None;
        }
        // SAFETY: caller guarantees `env` points to a live `JNINativeInterface*`.
        let table = unsafe { *env };
        if table.is_null() {
            return None;
        }
        // SAFETY: caller passes a verified slot index `< 233`.
        let fp = unsafe { *table.add(idx) };
        (!fp.is_null()).then_some(fp)
    }

    unsafe fn exception_check(env: *mut JNIEnv) -> bool {
        type Fn = unsafe extern "system" fn(*mut JNIEnv) -> JBoolean;
        let Some(fp) = (unsafe { slot(env, IDX_EXCEPTION_CHECK) }) else {
            return false;
        };
        // SAFETY: `IDX_EXCEPTION_CHECK` matches `jboolean (*ExceptionCheck)(JNIEnv*)`.
        let func: Fn = unsafe { core::mem::transmute(fp) };
        unsafe { func(env) != 0 }
    }

    unsafe fn exception_clear(env: *mut JNIEnv) {
        type Fn = unsafe extern "system" fn(*mut JNIEnv);
        if let Some(fp) = unsafe { slot(env, IDX_EXCEPTION_CLEAR) } {
            // SAFETY: `IDX_EXCEPTION_CLEAR` matches `void (*ExceptionClear)(JNIEnv*)`.
            let func: Fn = unsafe { core::mem::transmute(fp) };
            unsafe { func(env) };
        }
    }

    unsafe fn delete_local_ref(env: *mut JNIEnv, obj: JObject) {
        if obj.is_null() {
            return;
        }
        type Fn = unsafe extern "system" fn(*mut JNIEnv, JObject);
        if let Some(fp) = unsafe { slot(env, IDX_DELETE_LOCAL_REF) } {
            // SAFETY: `IDX_DELETE_LOCAL_REF` matches `void (*DeleteLocalRef)(JNIEnv*, jobject)`.
            let func: Fn = unsafe { core::mem::transmute(fp) };
            unsafe { func(env, obj) };
        }
    }

    /// Read a Java `String` using UTF-16 (`GetStringChars`) to avoid Modified-UTF-8 aborts.
    ///
    /// # Safety
    /// `env` and non-null `js` must be valid JNI handles for the active call frame.
    pub unsafe fn read_jstring(env: *mut JNIEnv, js: JString) -> Option<String> {
        if env.is_null() || js.is_null() {
            return None;
        }
        type GetLenFn = unsafe extern "system" fn(*mut JNIEnv, JString) -> JSize;
        type GetCharsFn =
            unsafe extern "system" fn(*mut JNIEnv, JString, *mut JBoolean) -> *const JChar;
        type ReleaseCharsFn = unsafe extern "system" fn(*mut JNIEnv, JString, *const JChar);

        let len_fp = unsafe { slot(env, IDX_GET_STRING_LENGTH)? };
        let get_fp = unsafe { slot(env, IDX_GET_STRING_CHARS)? };
        let rel_fp = unsafe { slot(env, IDX_RELEASE_STRING_CHARS)? };

        // SAFETY: slot indices verified against NDK 27.2 `jni.h`.
        let get_len: GetLenFn = unsafe { core::mem::transmute(len_fp) };
        let get_chars: GetCharsFn = unsafe { core::mem::transmute(get_fp) };
        let release_chars: ReleaseCharsFn = unsafe { core::mem::transmute(rel_fp) };

        const MAX_JNI_UTF16_LEN: i32 = 1024 * 1024;
        let len = unsafe { get_len(env, js) };
        if !(0..=MAX_JNI_UTF16_LEN).contains(&len) {
            return None;
        }
        if len == 0 {
            return Some(String::new());
        }
        let ptr = unsafe { get_chars(env, js, ptr::null_mut()) };
        if ptr.is_null() {
            if unsafe { exception_check(env) } {
                unsafe { exception_clear(env) };
            }
            return None;
        }
        // SAFETY: `ptr` holds `len` UTF-16 code units until `release_chars` is called.
        let utf16 = unsafe { core::slice::from_raw_parts(ptr, len as usize) };
        let value = String::from_utf16_lossy(utf16);
        unsafe { release_chars(env, js, ptr) };
        Some(value)
    }

    /// Allocate a Java `String[]` via UTF-16 `NewString` (immune to Modified-UTF-8 CheckJNI).
    ///
    /// # Safety
    /// `env` must be a valid JNI environment pointer for the current thread.
    pub unsafe fn build_string_array(env: *mut JNIEnv, rows: &[String]) -> JObjectArray {
        type FindClassFn = unsafe extern "system" fn(*mut JNIEnv, *const c_char) -> JClass;
        type NewArrayFn =
            unsafe extern "system" fn(*mut JNIEnv, JSize, JClass, JObject) -> JObjectArray;
        type NewStringFn = unsafe extern "system" fn(*mut JNIEnv, *const JChar, JSize) -> JString;
        type SetElemFn = unsafe extern "system" fn(*mut JNIEnv, JObjectArray, JSize, JObject);

        let (Some(find_fp), Some(new_arr_fp), Some(new_str_fp), Some(set_elem_fp)) = (unsafe {
            (
                slot(env, IDX_FIND_CLASS),
                slot(env, IDX_NEW_OBJECT_ARRAY),
                slot(env, IDX_NEW_STRING),
                slot(env, IDX_SET_OBJECT_ARRAY_ELEMENT),
            )
        }) else {
            return ptr::null_mut();
        };

        // SAFETY: slot indices verified against NDK 27.2 `jni.h`.
        let find_class: FindClassFn = unsafe { core::mem::transmute(find_fp) };
        let new_array: NewArrayFn = unsafe { core::mem::transmute(new_arr_fp) };
        let new_string: NewStringFn = unsafe { core::mem::transmute(new_str_fp) };
        let set_elem: SetElemFn = unsafe { core::mem::transmute(set_elem_fp) };

        let string_cls = unsafe { find_class(env, c"java/lang/String".as_ptr()) };
        if string_cls.is_null() || unsafe { exception_check(env) } {
            unsafe {
                exception_clear(env);
                delete_local_ref(env, string_cls);
            }
            return ptr::null_mut();
        }
        let Ok(count) = JSize::try_from(rows.len()) else {
            unsafe { delete_local_ref(env, string_cls) };
            return ptr::null_mut();
        };
        let array = unsafe { new_array(env, count, string_cls, ptr::null_mut()) };
        unsafe { delete_local_ref(env, string_cls) };
        if array.is_null() || unsafe { exception_check(env) } {
            unsafe {
                exception_clear(env);
                delete_local_ref(env, array);
            }
            return ptr::null_mut();
        }
        for (idx, row) in rows.iter().enumerate() {
            let utf16: Vec<u16> = row.encode_utf16().collect();
            let Ok(char_len) = JSize::try_from(utf16.len()) else {
                continue;
            };
            let Ok(jidx) = JSize::try_from(idx) else {
                break;
            };
            let elem = unsafe { new_string(env, utf16.as_ptr(), char_len) };
            if elem.is_null() || unsafe { exception_check(env) } {
                unsafe {
                    exception_clear(env);
                    delete_local_ref(env, elem);
                }
                continue;
            }
            unsafe {
                set_elem(env, array, jidx, elem);
                if exception_check(env) {
                    exception_clear(env);
                }
                delete_local_ref(env, elem);
            }
        }
        array
    }
}

unsafe extern "C" {
    /// Write to logcat (`liblog`).
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

thread_local! {
    /// Main-thread JNI runtime state (`Activity`/`SurfaceView`/`Choreographer` run on the UI looper).
    static RUNTIME: RefCell<Option<HostRuntime>> = const { RefCell::new(None) };
}

/// Physical display and logical framebuffer dimensions.
#[derive(Clone, Copy, Debug)]
struct ViewportMetrics {
    display_width: u32,
    display_height: u32,
    render_width: u32,
    render_height: u32,
}

impl ViewportMetrics {
    fn from_display(display_width: u32, display_height: u32) -> Self {
        let dw = display_width.max(1);
        let dh = display_height.max(1);
        let rw = TARGET_RENDER_WIDTH.min(dw).max(1);
        let rh = ((u64::from(rw) * u64::from(dh)) / u64::from(dw)).max(1) as u32;
        Self {
            display_width: dw,
            display_height: dh,
            render_width: rw,
            render_height: rh,
        }
    }

    fn logical_to_screen(self, lx: f32, ly: f32) -> (i32, i32) {
        let sx = (lx * (self.display_width as f32 / self.render_width as f32)).round() as i32;
        let sy = (ly * (self.display_height as f32 / self.render_height as f32)).round() as i32;
        (sx, sy)
    }

    fn screen_to_logical(self, sx: f32, sy: f32) -> (f32, f32) {
        let dw = self.display_width.max(1) as f32;
        let dh = self.display_height.max(1) as f32;
        let rw = self.render_width.max(1) as f32;
        let rh = self.render_height.max(1) as f32;
        (sx * (rw / dw), sy * (rh / dh))
    }
}

/// Snapshot key used to detect state/screen transitions for dynamic log emission.
#[derive(Clone, Debug, Eq, PartialEq)]
struct StateSignature {
    instance_id: u64,
    mobile_tab: usize,
    router_hash: String,
    command_palette_open: bool,
}

impl StateSignature {
    fn from_app(app: &WorkbenchApp) -> Self {
        Self {
            instance_id: app.preview().instance_id(),
            mobile_tab: app.mobile_tab(),
            router_hash: app.router_hash(),
            command_palette_open: app.command_palette_open(),
        }
    }
}

/// Active rendering session bound to a live `ANativeWindow`.
struct HostState {
    surface: AndroidSurface,
    window_id: WindowId,
    app: WorkbenchApp,
    metrics: ViewportMetrics,
    last_signature: StateSignature,
    prev_ax_nodes: BTreeSet<NodeId>,
    search_query: String,
    started: Instant,
    last_present: Instant,
}

/// Persistent process-level state surviving `surfaceDestroyed -> surfaceCreated`.
struct HostRuntime {
    lifecycle: WindowLifecycleState,
    host: Option<HostState>,
    pending_events: Vec<NativeEvent>,
    pending_safe_area: Option<AndroidSafeInsets>,
    pending_env: Vec<AndroidEnvironmentEvent>,
    pending_back: u32,
    dirty: bool,
    failed: bool,
}

impl HostRuntime {
    fn new() -> Self {
        Self {
            lifecycle: WindowLifecycleState::new(),
            host: None,
            pending_events: Vec::new(),
            pending_safe_area: None,
            pending_env: Vec::new(),
            pending_back: 0,
            dirty: false,
            failed: false,
        }
    }
}

fn with_runtime<R>(f: impl FnOnce(&mut HostRuntime) -> R) -> Option<R> {
    RUNTIME.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        let rt = guard.get_or_insert_with(HostRuntime::new);
        Some(f(rt))
    })
}

fn catch_jni<R>(label: &'static std::ffi::CStr, fallback: R, f: impl FnOnce() -> R) -> R {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(_) => {
            // SAFETY: static C string literals avoid heap allocation or secondary panics across FFI.
            unsafe {
                __android_log_write(6, c"FORMA_E2E".as_ptr(), label.as_ptr());
            }
            fallback
        }
    }
}

/// Attach an acquired `ANativeWindow*` while the caller's RAII guard retains ownership.
///
/// # Safety
/// `window` must guard a live `ANativeWindow*` for the duration of this call.
unsafe fn bind_acquired_window(
    rt: &mut HostRuntime,
    window: &NativeWindowGuard,
    hint_width: u32,
    hint_height: u32,
) {
    let raw_window = window.as_ptr();
    let handle = unsafe { window_handle_from_raw(raw_window.cast()) };
    match rt.lifecycle.on_init_window(handle) {
        LifecycleAction::BindWindow(_) => {
            // Drop any prior surface before rebinding to avoid stale ANativeWindow reuse.
            drop(rt.host.take());
            match boot(rt, raw_window, hint_width, hint_height) {
                Ok(booted) => {
                    rt.host = Some(booted);
                    rt.failed = false;
                    e2e_log("e2e_boot ready");
                }
                Err(error) => {
                    rt.failed = true;
                    e2e_log(&format!("e2e_boot_failed {error:?}"));
                }
            }
        }
        LifecycleAction::DropWindow => {
            drop(rt.host.take());
        }
        LifecycleAction::None => {}
    }
}

/// Open `AndroidSurface`, construct mobile `WorkbenchApp`, present first frame, log coords.
fn boot(
    rt: &mut HostRuntime,
    window: *mut ndk::ANativeWindow,
    hint_width: u32,
    hint_height: u32,
) -> Result<HostState, FormaError> {
    let raw_w = if hint_width > 0 {
        hint_width
    } else {
        // SAFETY: `window` is a live `ANativeWindow*` acquired by caller.
        unsafe { ndk::ANativeWindow_getWidth(window) }.max(1) as u32
    };
    let raw_h = if hint_height > 0 {
        hint_height
    } else {
        // SAFETY: `window` is a live `ANativeWindow*` acquired by caller.
        unsafe { ndk::ANativeWindow_getHeight(window) }.max(1) as u32
    };
    let metrics = ViewportMetrics::from_display(raw_w, raw_h);
    e2e_log(&format!(
        "e2e_display {}x{} render {}x{}",
        metrics.display_width, metrics.display_height, metrics.render_width, metrics.render_height
    ));

    let mut surface = AndroidSurface::new();
    // SAFETY: `window` is non-null and kept alive until `ANativeWindow_release` after this call.
    let handle = unsafe { window_handle_from_raw(window.cast()) }.ok_or_else(|| {
        FormaError::InvalidOperation {
            reason: String::from("ANativeWindow handle is null"),
        }
    })?;
    surface.attach_window(handle)?;
    if let Some(insets) = rt.pending_safe_area {
        surface.set_safe_area(insets);
    }
    for env_event in rt.pending_env.drain(..) {
        surface.push_environment_event(env_event);
    }
    for _ in 0..rt.pending_back {
        surface.push_back_invoked();
    }
    rt.pending_back = 0;

    let window_id = surface.open(&WindowSpec::new(
        "FormaUI Workbench v2",
        metrics.render_width,
        metrics.render_height,
    ))?;

    let safe_area = SafeAreaInsets::for_platform(Platform::Android);
    let mut app = WorkbenchApp::new_for_platform(
        Platform::Android,
        metrics.render_width,
        metrics.render_height,
        safe_area,
    )?;
    let frame = app.render_frame()?;
    surface.present_frame(
        window_id,
        PresentFrame::CpuPixels {
            pixels: Arc::new(frame),
            damage: Vec::new(),
        },
    )?;

    let last_signature = StateSignature::from_app(&app);
    let now = Instant::now();
    let mut host = HostState {
        surface,
        window_id,
        app,
        metrics,
        last_signature,
        prev_ax_nodes: BTreeSet::new(),
        search_query: String::new(),
        started: now,
        last_present: now,
    };
    sync_accesskit(&mut host);
    log_state_actions_and_ax(&host, true);
    Ok(host)
}

/// Encode the live shell AX tree into v3 wire format and merge it into `AndroidSurface`.
fn sync_accesskit(host: &mut HostState) {
    let mut current = BTreeSet::new();
    let mut changed = Vec::new();
    for (id, _) in host.app.shell_ax().entries() {
        current.insert(id);
        changed.push(id);
    }
    let removed: Vec<NodeId> = host.prev_ax_nodes.difference(&current).copied().collect();
    host.prev_ax_nodes = current;
    let update = TreeUpdate {
        changed,
        removed,
        focus: host.app.shell_focus(),
    };
    let serialized = forma_runtime::encode_tree_update(&update, host.app.shell_ax());
    host.surface
        .apply_accesskit(&AccessKitTreeUpdate { serialized });
}

/// Emit `e2e_state`, live physical centers for active actions, and shell AX summary/JSON.
fn log_state_actions_and_ax(host: &HostState, include_ax_json: bool) {
    let preview = host.app.preview();
    let addons = preview.addons();
    let instance_id = preview.instance_id();
    let tab = host.app.mobile_tab();
    let case_id = &preview.active_case().id;
    let theme = addons.theme.slug();
    let brand = addons.brand.slug();
    let router_hash = host.app.router_hash();
    e2e_log(&format!(
        "e2e_state instance={instance_id} tab={tab} case={case_id} theme={theme} brand={brand} stories={} hash={router_hash}",
        host.app.catalog().entries().len()
    ));

    let shell_ax_count = host.app.shell_ax().len();
    e2e_log(&format!(
        "e2e_ax count={shell_ax_count} tab={tab} case={case_id} theme={theme} brand={brand}"
    ));

    for action in TRACKED_ACTIONS {
        if let Some((lx, ly)) = host.app.action_center(action) {
            let (sx, sy) = host.metrics.logical_to_screen(lx, ly);
            e2e_log(&format!(
                "e2e_action name={action} sx={sx} sy={sy} lx={lx:.1} ly={ly:.1}"
            ));
        }
    }

    if include_ax_json {
        let json = host.app.export_ax_json().to_string();
        let mut chunks = Vec::new();
        let mut start = 0;
        while start < json.len() {
            let mut end = (start + AX_CHUNK_BYTES).min(json.len());
            while end < json.len() && !json.is_char_boundary(end) {
                end -= 1;
            }
            if end == start {
                end = json.len();
            }
            chunks.push(&json[start..end]);
            start = end;
        }
        let total = chunks.len();
        for (idx, slice) in chunks.iter().enumerate() {
            e2e_log(&format!("e2e_ax_json i={idx} n={total} data={slice}"));
        }
    }
}

fn e2e_log(line: &str) {
    let Ok(text) = CString::new(line) else {
        return;
    };
    // SAFETY: both pointers are valid NUL-terminated strings.
    unsafe {
        __android_log_write(4, c"FORMA_E2E".as_ptr(), text.as_ptr());
    }
}

fn argb_to_rgba(argb: i32) -> [u8; 4] {
    let bits = argb as u32;
    [
        ((bits >> 16) & 0xFF) as u8,
        ((bits >> 8) & 0xFF) as u8,
        (bits & 0xFF) as u8,
        ((bits >> 24) & 0xFF) as u8,
    ]
}

fn format_ax_row(
    el: &forma_platform::android::AndroidAxElement,
    metrics: ViewportMetrics,
) -> Option<String> {
    let index = el.id >> 32;
    if index > i32::MAX as u64 {
        return None;
    }
    let (left, top, right, bottom) = match el.rect {
        Some([x, y, w, h]) if [x, y, w, h].iter().all(|v| v.is_finite()) => {
            let (l, t) = metrics.logical_to_screen(x, y);
            let (r, b) = metrics.logical_to_screen(x + w.max(0.0), y + h.max(0.0));
            (l, t, r.max(l), b.max(t))
        }
        _ => (
            0,
            0,
            metrics.display_width as i32,
            metrics.display_height as i32,
        ),
    };
    let clean_name = el.name.replace(['\t', '\n', '\r'], " ");
    Some(format!(
        "{index}\t{}\t{left}\t{top}\t{right}\t{bottom}\t{}\t{clean_name}",
        el.role, el.states
    ))
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeInit(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
) {
    catch_jni(c"e2e_panic nativeInit", (), || {
        RUNTIME.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                *guard = Some(HostRuntime::new());
            }
        });
        e2e_log("e2e_boot pending-window");
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnSurfaceCreated(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    surface_obj: jni::JObject,
) {
    catch_jni(c"e2e_panic nativeOnSurfaceCreated", (), || {
        if env.is_null() || surface_obj.is_null() {
            return;
        }
        // SAFETY: `env` and `surface_obj` are live JNI arguments for this call.
        let raw_window = unsafe { ndk::ANativeWindow_fromSurface(env, surface_obj) };
        // SAFETY: `raw_window` is either null or holds a fresh ref from `ANativeWindow_fromSurface`.
        let Some(window) = (unsafe { NativeWindowGuard::new(raw_window) }) else {
            e2e_log("e2e_fatal ANativeWindow_fromSurface returned null");
            return;
        };
        let _ = with_runtime(|rt| unsafe { bind_acquired_window(rt, &window, 0, 0) });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnSurfaceChanged(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    surface_obj: jni::JObject,
    width: i32,
    height: i32,
) {
    catch_jni(c"e2e_panic nativeOnSurfaceChanged", (), || {
        if width <= 0 || height <= 0 {
            return;
        }
        let (dw, dh) = (width as u32, height as u32);
        let need_bind = with_runtime(|rt| rt.host.is_none()).unwrap_or(false);
        if need_bind {
            if env.is_null() || surface_obj.is_null() {
                return;
            }
            // SAFETY: `env` and `surface_obj` are live JNI arguments for this call.
            let raw_window = unsafe { ndk::ANativeWindow_fromSurface(env, surface_obj) };
            // SAFETY: `raw_window` is either null or holds a fresh ref from `ANativeWindow_fromSurface`.
            if let Some(window) = unsafe { NativeWindowGuard::new(raw_window) } {
                let _ = with_runtime(|rt| unsafe { bind_acquired_window(rt, &window, dw, dh) });
            }
            return;
        }
        let _ = with_runtime(|rt| {
            if let Some(host) = rt.host.as_mut()
                && (host.metrics.display_width != dw || host.metrics.display_height != dh)
            {
                host.metrics = ViewportMetrics::from_display(dw, dh);
                host.surface
                    .resize(host.metrics.render_width, host.metrics.render_height);
                rt.dirty = true;
                e2e_log(&format!(
                    "e2e_display {}x{} render {}x{}",
                    host.metrics.display_width,
                    host.metrics.display_height,
                    host.metrics.render_width,
                    host.metrics.render_height
                ));
            }
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnSurfaceDestroyed(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
) {
    catch_jni(c"e2e_panic nativeOnSurfaceDestroyed", (), || {
        let _ = with_runtime(|rt| {
            let _ = rt.lifecycle.on_term_window();
            drop(rt.host.take());
            e2e_log("e2e_term_window dropped");
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeTick(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    _frame_time_nanos: i64,
) -> jni::JBoolean {
    catch_jni(c"e2e_panic nativeTick", 0, || {
        let keep_running = with_runtime(|rt| {
            if rt.failed {
                return false;
            }
            let Some(host) = rt.host.as_mut() else {
                return true;
            };
            // `nativeOnKey` and `nativePerformAxAction` flush older surface events into
            // `pending_events` before appending, so pending events always precede surface events.
            let mut drained = std::mem::take(&mut rt.pending_events);
            drained.extend(host.surface.take_native_events());
            // Drain IME and environment FIFOs every frame so neither 256-entry queue backs up.
            let mut search_changed = false;
            for event in host.surface.take_ime_events() {
                if let ImeEvent::Commit(text) = event {
                    let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
                    if !filtered.is_empty() {
                        host.search_query.push_str(&filtered);
                        search_changed = true;
                        e2e_log(&format!(
                            "e2e_ime len={} query={}",
                            filtered.len(),
                            host.search_query
                        ));
                    }
                }
            }
            let _env_events = host.surface.take_environment_events();
            let inputs: Vec<EngineInput> = drained.iter().filter_map(input_event).collect();
            let had_inputs = !inputs.is_empty();
            let step: Result<bool, FormaError> = (|| {
                if had_inputs {
                    e2e_log(&format!("e2e_input n={} {:?}", inputs.len(), inputs));
                    host.app.dispatch_shell_inputs(&inputs)?;
                }
                if search_changed {
                    host.app.set_search_query(&host.search_query)?;
                }
                let should_present = had_inputs
                    || search_changed
                    || rt.dirty
                    || host.last_present.elapsed() >= HEARTBEAT_PRESENT_INTERVAL;
                if should_present {
                    rt.dirty = false;
                    let sig = StateSignature::from_app(&host.app);
                    let changed = sig != host.last_signature;
                    let frame = host.app.render_frame()?;
                    host.surface.present_frame(
                        host.window_id,
                        PresentFrame::CpuPixels {
                            pixels: Arc::new(frame),
                            damage: Vec::new(),
                        },
                    )?;
                    host.last_present = Instant::now();
                    if changed {
                        host.last_signature = sig;
                        sync_accesskit(host);
                        log_state_actions_and_ax(host, true);
                    }
                }
                if host.started.elapsed() > E2E_DURATION {
                    e2e_log("e2e_timeout");
                    return Ok(false);
                }
                Ok(true)
            })();
            match step {
                Ok(alive) => alive,
                Err(error) => {
                    rt.failed = true;
                    e2e_log(&format!("e2e_fatal {error:?}"));
                    false
                }
            }
        })
        .unwrap_or(false);
        u8::from(keep_running)
    })
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnTouch(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    kind: i32,
    raw_x: f32,
    raw_y: f32,
) {
    catch_jni(c"e2e_panic nativeOnTouch", (), || {
        if !raw_x.is_finite() || !raw_y.is_finite() || !(0..=3).contains(&kind) {
            return;
        }
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            let (x, y) = host.metrics.screen_to_logical(raw_x, raw_y);
            if kind == 0 {
                e2e_log(&format!(
                    "e2e_motion down raw=({raw_x:.1},{raw_y:.1}) scaled=({x:.1},{y:.1})"
                ));
            } else if kind == 2 {
                e2e_log(&format!(
                    "e2e_motion up raw=({raw_x:.1},{raw_y:.1}) scaled=({x:.1},{y:.1})"
                ));
            }
            host.surface
                .push_touch_event(host.window_id, kind as u8, x, y);
            rt.dirty = true;
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnKey(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    keycode: i32,
    shift: jni::JBoolean,
    pressed: jni::JBoolean,
) -> jni::JBoolean {
    catch_jni(c"e2e_panic nativeOnKey", 0, || {
        let handled = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return false;
            };
            let before = host.surface.take_native_events();
            host.surface
                .push_key_event(host.window_id, keycode, shift != 0, pressed != 0);
            let after = host.surface.take_native_events();
            let pushed = !after.is_empty();
            rt.pending_events.extend(before);
            rt.pending_events.extend(after);
            if pushed {
                rt.dirty = true;
            }
            pushed
        })
        .unwrap_or(false);
        u8::from(handled)
    })
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnTextInput(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    text: jni::JString,
) {
    catch_jni(c"e2e_panic nativeOnTextInput", (), || {
        let Some(value) = (unsafe { jni::read_jstring(env, text) }) else {
            return;
        };
        let _ = with_runtime(|rt| {
            if let Some(host) = rt.host.as_mut() {
                host.surface.push_text_input(value);
                rt.dirty = true;
            }
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnComposition(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    phase: i32,
    text: jni::JString,
) {
    catch_jni(c"e2e_panic nativeOnComposition", (), || {
        let value = unsafe { jni::read_jstring(env, text) }.unwrap_or_default();
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            match phase {
                0 => host.surface.push_composition_began(),
                1 => host.surface.push_composition_updated(value),
                2 => host.surface.push_composition_ended(value),
                3 => host.surface.push_composition_cancelled(),
                _ => return,
            }
            rt.dirty = true;
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnSafeArea(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
) {
    catch_jni(c"e2e_panic nativeOnSafeArea", (), || {
        let Some(insets) = AndroidSafeInsets::new(top, right, bottom, left) else {
            return;
        };
        let _ = with_runtime(|rt| {
            rt.pending_safe_area = Some(insets);
            if let Some(host) = rt.host.as_mut() {
                host.surface.set_safe_area(insets);
            }
            e2e_log(&format!(
                "e2e_safe_area top={top:.1} right={right:.1} bottom={bottom:.1} left={left:.1}"
            ));
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnBackInvoked(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
) {
    catch_jni(c"e2e_panic nativeOnBackInvoked", (), || {
        let _ = with_runtime(|rt| {
            if let Some(host) = rt.host.as_mut() {
                host.surface.push_back_invoked();
                let count = host.surface.take_back_invoked_count();
                e2e_log(&format!("e2e_back count={count}"));
            } else {
                rt.pending_back = rt.pending_back.saturating_add(1);
                e2e_log(&format!("e2e_back count={}", rt.pending_back));
            }
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnEnvironment(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    is_dark: jni::JBoolean,
    high_contrast: jni::JBoolean,
    reduced_motion: jni::JBoolean,
    has_accent: jni::JBoolean,
    accent_argb: i32,
) {
    catch_jni(c"e2e_panic nativeOnEnvironment", (), || {
        let scheme = if is_dark != 0 {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        let contrast = if high_contrast != 0 {
            ContrastMode::High
        } else {
            ContrastMode::Standard
        };
        let reduced = reduced_motion != 0;
        let accent = (has_accent != 0).then(|| argb_to_rgba(accent_argb));
        let _ = with_runtime(|rt| {
            let mut events = vec![
                AndroidEnvironmentEvent::ColorSchemeChanged(scheme),
                AndroidEnvironmentEvent::ContrastModeChanged(contrast),
                AndroidEnvironmentEvent::ReducedMotionChanged(reduced),
            ];
            if let Some(rgba) = accent {
                events.push(AndroidEnvironmentEvent::DynamicAccentChanged(rgba));
            }
            if let Some(host) = rt.host.as_mut() {
                for ev in events {
                    host.surface.push_environment_event(ev);
                }
            } else {
                rt.pending_env.extend(events);
            }
            e2e_log(&format!(
                "e2e_env dark={} hc={} reduced={} accent={accent:?}",
                is_dark != 0,
                high_contrast != 0,
                reduced
            ));
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeGetAxNodes(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
) -> jni::JObjectArray {
    catch_jni(c"e2e_panic nativeGetAxNodes", ptr::null_mut(), || {
        let rows = with_runtime(|rt| {
            let Some(host) = rt.host.as_ref() else {
                return Vec::new();
            };
            host.surface
                .accessibility_elements()
                .iter()
                .filter_map(|el| format_ax_row(el, host.metrics))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        // SAFETY: `env` is valid for the active JNI call.
        unsafe { jni::build_string_array(env, &rows) }
    })
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativePerformAxAction(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    virtual_view_id: i32,
    action: i32,
) -> jni::JBoolean {
    catch_jni(c"e2e_panic nativePerformAxAction", 0, || {
        if virtual_view_id < 0 {
            return 0;
        }
        let handled = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return false;
            };
            let target_idx = virtual_view_id as u64;
            let elements = host.surface.accessibility_elements();
            let Some(el) = elements.iter().find(|e| (e.id >> 32) == target_idx) else {
                return false;
            };
            match action {
                AX_ACTION_ACCESSIBILITY_FOCUS => true,
                AX_ACTION_CLICK => {
                    host.surface.push_semantic_action(el.id, AxAction::Press);
                    let resolved = host.surface.take_semantic_actions();
                    if resolved.is_empty() {
                        return false;
                    }
                    if let Some([x, y, w, h]) = el.rect
                        && [x, y, w, h].iter().all(|v| v.is_finite())
                    {
                        let cx = x + w * 0.5;
                        let cy = y + h * 0.5;
                        // Preserve strict FIFO ordering with any earlier touch events.
                        rt.pending_events.extend(host.surface.take_native_events());
                        rt.pending_events.push(NativeEvent::PointerPressed {
                            id: host.window_id,
                            x: cx,
                            y: cy,
                        });
                        rt.pending_events.push(NativeEvent::PointerReleased {
                            id: host.window_id,
                            x: cx,
                            y: cy,
                        });
                        rt.dirty = true;
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            }
        })
        .unwrap_or(false);
        u8::from(handled)
    })
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeShutdown(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
) {
    catch_jni(c"e2e_panic nativeShutdown", (), || {
        RUNTIME.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut()
                && let Some(mut rt) = guard.take()
            {
                let _ = rt.lifecycle.on_destroy();
                drop(rt.host.take());
            }
        });
        e2e_log("e2e_exit");
    });
}

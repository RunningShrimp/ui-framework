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
    AccessKitTreeUpdate, ColorScheme, ContrastMode, FoldPosture, FormaError, NodeId, TreeUpdate,
};
use forma_platform::android::hybrid::AndroidHybridSurfaceHost;
use forma_platform::android::{
    AndroidEditorBuffer, AndroidEnvironmentEvent, AndroidSafeInsets, AndroidSurface,
    LifecycleAction, WindowLifecycleState, window_handle_from_raw,
};
use forma_platform::{SessionEvent, SessionSnapshotSlot, SessionStateSnapshot};
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    AxAction, ImeEvent, PresentFrame, PresentTarget, Surface, ThemeProvider, WindowId, WindowSpec,
};
use forma_workbench::{UseCaseCatalog, WorkbenchApp};

use crate::{
    HostClipboardQueueBridge, HostHybridQueueBridge, HostPayload, MAX_MOTION_POINTERS,
    MAX_PENDING_NATIVE_EVENTS, MAX_PENDING_SESSION_EVENTS, NativeInputBatch, RouteStack,
    ViewportMetrics, apply_android_env_to_app, apply_session_event, fold_posture_from_jni,
    ime_cursor_rect_to_screen, pack_node_id, push_pending_events_bounded, rebuild_app_for_route,
    safe_area_from_android, sanitize_dpr, split_native_events_chronological,
    translate_android_motion_samples, translate_android_scroll, validate_android_clipboard_payload,
};

/// Automatic finish timeout (leaves plenty of time for multi-tab adb captures).
const E2E_DURATION: Duration = Duration::from_secs(90);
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
    // SAFETY: caller transfers sole ownership of a live `ANativeWindow*` ref (or null); `Drop` calls `ANativeWindow_release`.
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
    pub type JIntArray = *mut c_void;
    pub type JFloatArray = *mut c_void;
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
    const IDX_GET_ARRAY_LENGTH: usize = 171;
    const IDX_NEW_OBJECT_ARRAY: usize = 172;
    const IDX_GET_OBJECT_ARRAY_ELEMENT: usize = 173;
    const IDX_SET_OBJECT_ARRAY_ELEMENT: usize = 174;
    const IDX_GET_INT_ARRAY_REGION: usize = 203;
    const IDX_GET_FLOAT_ARRAY_REGION: usize = 205;
    const IDX_SET_FLOAT_ARRAY_REGION: usize = 213;
    const IDX_EXCEPTION_CHECK: usize = 228;

    /// # Safety
    /// `env` must be a valid JNI environment pointer for the current thread and `idx` must
    /// match the `JNINativeInterface` slot for the target signature.
    // SAFETY: caller guarantees `env` is a live `JNIEnv*` for this thread and `idx` is a verified slot `< 233`.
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

    // SAFETY: `env` must be a valid `JNIEnv*` for the current thread (null `env` is guarded in `slot`).
    unsafe fn exception_check(env: *mut JNIEnv) -> bool {
        type Fn = unsafe extern "system" fn(*mut JNIEnv) -> JBoolean;
        // SAFETY: `env` is valid per `exception_check` contract; `IDX_EXCEPTION_CHECK` (228) is a verified slot `< 233`.
        let Some(fp) = (unsafe { slot(env, IDX_EXCEPTION_CHECK) }) else {
            return false;
        };
        // SAFETY: `IDX_EXCEPTION_CHECK` matches `jboolean (*ExceptionCheck)(JNIEnv*)`.
        let func: Fn = unsafe { core::mem::transmute(fp) };
        unsafe { func(env) != 0 }
    }

    // SAFETY: `env` must be a valid `JNIEnv*` for the current thread (null `env` is guarded in `slot`).
    unsafe fn exception_clear(env: *mut JNIEnv) {
        type Fn = unsafe extern "system" fn(*mut JNIEnv);
        // SAFETY: `env` is valid per `exception_clear` contract; `IDX_EXCEPTION_CLEAR` (17) is a verified slot `< 233`.
        if let Some(fp) = unsafe { slot(env, IDX_EXCEPTION_CLEAR) } {
            // SAFETY: `IDX_EXCEPTION_CLEAR` matches `void (*ExceptionClear)(JNIEnv*)`.
            let func: Fn = unsafe { core::mem::transmute(fp) };
            unsafe { func(env) };
        }
    }

    // SAFETY: `env` must be a valid `JNIEnv*` for this thread and non-null `obj` an unfreed local ref in this frame.
    unsafe fn delete_local_ref(env: *mut JNIEnv, obj: JObject) {
        if obj.is_null() {
            return;
        }
        type Fn = unsafe extern "system" fn(*mut JNIEnv, JObject);
        // SAFETY: `env` is valid per `delete_local_ref` contract; `IDX_DELETE_LOCAL_REF` (23) is a verified slot `< 233`.
        if let Some(fp) = unsafe { slot(env, IDX_DELETE_LOCAL_REF) } {
            // SAFETY: `IDX_DELETE_LOCAL_REF` matches `void (*DeleteLocalRef)(JNIEnv*, jobject)`.
            let func: Fn = unsafe { core::mem::transmute(fp) };
            unsafe { func(env, obj) };
        }
    }

    const DEFAULT_MAX_JNI_UTF16_LEN: i32 = 1024 * 1024;

    /// Read a Java `String` using UTF-16 (`GetStringChars`) with the default 1M UTF-16 cap.
    ///
    /// # Safety
    /// `env` and non-null `js` must be valid JNI handles for the active call frame.
    // SAFETY: caller guarantees `env` and non-null `js` are valid JNI handles for the active call frame.
    pub unsafe fn read_jstring(env: *mut JNIEnv, js: JString) -> Option<String> {
        // SAFETY: caller guarantees `env` and `js` are valid JNI handles for this call frame.
        unsafe { read_jstring_with_limit(env, js, DEFAULT_MAX_JNI_UTF16_LEN) }
    }

    /// Read a Java `String` using UTF-16 (`GetStringChars`) enforcing `max_utf16_len`
    /// (avoids Modified-UTF-8 aborts while supporting 4 MiB clipboard payloads).
    ///
    /// # Safety
    /// `env` and non-null `js` must be valid JNI handles for the active call frame.
    // SAFETY: caller guarantees `env` and non-null `js` are valid JNI handles for the active call frame.
    pub unsafe fn read_jstring_with_limit(
        env: *mut JNIEnv,
        js: JString,
        max_utf16_len: i32,
    ) -> Option<String> {
        if env.is_null() || js.is_null() || max_utf16_len < 0 {
            return None;
        }
        type GetLenFn = unsafe extern "system" fn(*mut JNIEnv, JString) -> JSize;
        type GetCharsFn =
            unsafe extern "system" fn(*mut JNIEnv, JString, *mut JBoolean) -> *const JChar;
        type ReleaseCharsFn = unsafe extern "system" fn(*mut JNIEnv, JString, *const JChar);

        // SAFETY: `env` is valid for this thread; slots 164 (len), 165 (get), 166 (release) are verified `< 233`.
        let len_fp = unsafe { slot(env, IDX_GET_STRING_LENGTH)? };
        let get_fp = unsafe { slot(env, IDX_GET_STRING_CHARS)? };
        let rel_fp = unsafe { slot(env, IDX_RELEASE_STRING_CHARS)? };

        // SAFETY: slot indices verified against NDK 27.2 `jni.h`.
        let get_len: GetLenFn = unsafe { core::mem::transmute(len_fp) };
        let get_chars: GetCharsFn = unsafe { core::mem::transmute(get_fp) };
        let release_chars: ReleaseCharsFn = unsafe { core::mem::transmute(rel_fp) };

        // SAFETY: `env` and `js` are non-null valid JNI handles; `get_len` matches `GetStringLength` (slot 164).
        let len = unsafe { get_len(env, js) };
        if !(0..=max_utf16_len).contains(&len) {
            return None;
        }
        if len == 0 {
            return Some(String::new());
        }
        // SAFETY: `env` and `js` are non-null valid JNI handles, `len` is in `1..=max_utf16_len`, and `isCopy` may be null.
        let ptr = unsafe { get_chars(env, js, ptr::null_mut()) };
        if ptr.is_null() {
            // SAFETY: `env` is a valid `JNIEnv*`; checks pending exception immediately after `GetStringChars` returned null.
            if unsafe { exception_check(env) } {
                // SAFETY: `env` is a valid `JNIEnv*` and `exception_check(env)` just returned true.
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

    /// Read a Java `String[]` capped strictly at `MAX_CLIPBOARD_FILE_URIS` (rejecting overflow,
    /// checking exceptions after `GetArrayLength` and `GetObjectArrayElement`, and releasing
    /// every non-null element local ref unconditionally).
    ///
    /// # Safety
    /// `env` and non-null `arr` must be valid JNI handles for the active call frame.
    // SAFETY: caller guarantees `env` and non-null `arr` are valid JNI handles for the active call frame.
    pub unsafe fn read_string_array(env: *mut JNIEnv, arr: JObjectArray) -> Option<Vec<String>> {
        if env.is_null() || arr.is_null() {
            return None;
        }
        type GetLenFn = unsafe extern "system" fn(*mut JNIEnv, JObjectArray) -> JSize;
        type GetElemFn = unsafe extern "system" fn(*mut JNIEnv, JObjectArray, JSize) -> JObject;
        // SAFETY: `env` is valid and slot indices match NDK 27.2 `jni.h`.
        let (Some(len_fp), Some(elem_fp)) = (unsafe {
            (
                slot(env, IDX_GET_ARRAY_LENGTH),
                slot(env, IDX_GET_OBJECT_ARRAY_ELEMENT),
            )
        }) else {
            return None;
        };
        // SAFETY: slot 171 matches `jsize (*GetArrayLength)(JNIEnv*, jarray)`.
        let get_len: GetLenFn = unsafe { core::mem::transmute(len_fp) };
        // SAFETY: slot 173 matches `jobject (*GetObjectArrayElement)(JNIEnv*, jobjectArray, jsize)`.
        let get_elem: GetElemFn = unsafe { core::mem::transmute(elem_fp) };

        // SAFETY: `env` and `arr` are non-null JNI handles for this frame.
        let len = unsafe { get_len(env, arr) };
        // SAFETY: immediate exception check per JNI contract.
        if unsafe { exception_check(env) } {
            // SAFETY: clears pending exception raised by `GetArrayLength`.
            unsafe { exception_clear(env) };
            return None;
        }
        if len < 0 || (len as usize) > forma_kernel::MAX_CLIPBOARD_FILE_URIS {
            return None;
        }
        let mut out = Vec::with_capacity(len as usize);
        for i in 0..len {
            // SAFETY: `0 <= i < len` verified above.
            let elem = unsafe { get_elem(env, arr, i) };
            // SAFETY: immediate exception check per JNI contract.
            if unsafe { exception_check(env) } {
                // SAFETY: clears pending exception raised by `GetObjectArrayElement`.
                unsafe { exception_clear(env) };
                if !elem.is_null() {
                    // SAFETY: releases element local ref before returning error.
                    unsafe { delete_local_ref(env, elem) };
                }
                return None;
            }
            if !elem.is_null() {
                // SAFETY: `elem` is a non-null `jstring` element owned as a local ref for this frame.
                let parsed = unsafe { read_jstring(env, elem) };
                // SAFETY: unconditionally delete local ref even if `read_jstring` returned `None`.
                unsafe { delete_local_ref(env, elem) };
                if let Some(s) = parsed {
                    out.push(s);
                }
            }
        }
        Some(out)
    }

    /// Read a Java `int[]` capped strictly at `max_len` via `GetIntArrayRegion`.
    ///
    /// # Safety
    /// `env` and non-null `arr` must be valid JNI handles for the active call frame.
    // SAFETY: caller guarantees `env` and non-null `arr` are valid JNI handles for this call frame.
    pub unsafe fn read_int_array(
        env: *mut JNIEnv,
        arr: JIntArray,
        max_len: usize,
    ) -> Option<Vec<i32>> {
        if env.is_null() || arr.is_null() {
            return None;
        }
        type GetLenFn = unsafe extern "system" fn(*mut JNIEnv, JIntArray) -> JSize;
        type GetRegionFn =
            unsafe extern "system" fn(*mut JNIEnv, JIntArray, JSize, JSize, *mut i32);
        // SAFETY: `env` is valid and slots 171 / 203 were verified against `jni.h`.
        let (Some(len_fp), Some(reg_fp)) = (unsafe {
            (
                slot(env, IDX_GET_ARRAY_LENGTH),
                slot(env, IDX_GET_INT_ARRAY_REGION),
            )
        }) else {
            return None;
        };
        // SAFETY: slot 171 matches `jsize (*GetArrayLength)(JNIEnv*, jarray)`.
        let get_len: GetLenFn = unsafe { core::mem::transmute(len_fp) };
        // SAFETY: slot 203 matches `void (*GetIntArrayRegion)(JNIEnv*, jintArray, jsize, jsize, jint*)`.
        let get_region: GetRegionFn = unsafe { core::mem::transmute(reg_fp) };
        // SAFETY: `env` and `arr` are non-null JNI handles for this frame.
        let len = unsafe { get_len(env, arr) };
        // SAFETY: immediate exception check per JNI contract.
        if unsafe { exception_check(env) } {
            // SAFETY: clears pending exception raised by `GetArrayLength`.
            unsafe { exception_clear(env) };
            return None;
        }
        if len < 0 || (len as usize) > max_len {
            return None;
        }
        if len == 0 {
            return Some(Vec::new());
        }
        let mut out = vec![0i32; len as usize];
        // SAFETY: `out` holds `len` writable `i32` slots and `0..len` is within `arr`.
        unsafe { get_region(env, arr, 0, len, out.as_mut_ptr()) };
        // SAFETY: immediate exception check per JNI contract.
        if unsafe { exception_check(env) } {
            // SAFETY: clears pending exception raised by `GetIntArrayRegion`.
            unsafe { exception_clear(env) };
            return None;
        }
        Some(out)
    }

    /// Read a Java `float[]` capped strictly at `max_len` via `GetFloatArrayRegion`.
    ///
    /// # Safety
    /// `env` and non-null `arr` must be valid JNI handles for the active call frame.
    // SAFETY: caller guarantees `env` and non-null `arr` are valid JNI handles for this call frame.
    pub unsafe fn read_float_array(
        env: *mut JNIEnv,
        arr: JFloatArray,
        max_len: usize,
    ) -> Option<Vec<f32>> {
        if env.is_null() || arr.is_null() {
            return None;
        }
        type GetLenFn = unsafe extern "system" fn(*mut JNIEnv, JFloatArray) -> JSize;
        type GetRegionFn =
            unsafe extern "system" fn(*mut JNIEnv, JFloatArray, JSize, JSize, *mut f32);
        // SAFETY: `env` is valid and slots 171 / 205 were verified against `jni.h`.
        let (Some(len_fp), Some(reg_fp)) = (unsafe {
            (
                slot(env, IDX_GET_ARRAY_LENGTH),
                slot(env, IDX_GET_FLOAT_ARRAY_REGION),
            )
        }) else {
            return None;
        };
        // SAFETY: slot 171 matches `jsize (*GetArrayLength)(JNIEnv*, jarray)`.
        let get_len: GetLenFn = unsafe { core::mem::transmute(len_fp) };
        // SAFETY: slot 205 matches `void (*GetFloatArrayRegion)(JNIEnv*, jfloatArray, jsize, jsize, jfloat*)`.
        let get_region: GetRegionFn = unsafe { core::mem::transmute(reg_fp) };
        // SAFETY: `env` and `arr` are non-null JNI handles for this frame.
        let len = unsafe { get_len(env, arr) };
        // SAFETY: immediate exception check per JNI contract.
        if unsafe { exception_check(env) } {
            // SAFETY: clears pending exception raised by `GetArrayLength`.
            unsafe { exception_clear(env) };
            return None;
        }
        if len < 0 || (len as usize) > max_len {
            return None;
        }
        if len == 0 {
            return Some(Vec::new());
        }
        let mut out = vec![0.0f32; len as usize];
        // SAFETY: `out` holds `len` writable `f32` slots and `0..len` is within `arr`.
        unsafe { get_region(env, arr, 0, len, out.as_mut_ptr()) };
        // SAFETY: immediate exception check per JNI contract.
        if unsafe { exception_check(env) } {
            // SAFETY: clears pending exception raised by `GetFloatArrayRegion`.
            unsafe { exception_clear(env) };
            return None;
        }
        Some(out)
    }

    /// Write `values` into a caller-provided Java `float[]` via `SetFloatArrayRegion` (zero alloc).
    ///
    /// # Safety
    /// `env` and non-null `arr` must be valid JNI handles for the active call frame.
    // SAFETY: caller guarantees `env` and non-null `arr` are valid JNI handles for the active call frame.
    pub unsafe fn write_float_array(env: *mut JNIEnv, arr: JFloatArray, values: &[f32]) -> bool {
        if env.is_null() || arr.is_null() {
            return false;
        }
        let Ok(count) = JSize::try_from(values.len()) else {
            return false;
        };
        type GetLenFn = unsafe extern "system" fn(*mut JNIEnv, JFloatArray) -> JSize;
        type SetRegionFn =
            unsafe extern "system" fn(*mut JNIEnv, JFloatArray, JSize, JSize, *const f32);
        // SAFETY: `env` is valid and slots 171 / 213 were verified against NDK 27.2 `jni.h`.
        let (Some(len_fp), Some(set_fp)) = (unsafe {
            (
                slot(env, IDX_GET_ARRAY_LENGTH),
                slot(env, IDX_SET_FLOAT_ARRAY_REGION),
            )
        }) else {
            return false;
        };
        // SAFETY: slot 171 matches `jsize (*GetArrayLength)(JNIEnv*, jarray)`.
        let get_len: GetLenFn = unsafe { core::mem::transmute(len_fp) };
        // SAFETY: slot 213 matches `void (*SetFloatArrayRegion)(JNIEnv*, jfloatArray, jsize, jsize, const jfloat*)`.
        let set_region: SetRegionFn = unsafe { core::mem::transmute(set_fp) };
        // SAFETY: `env` and `arr` are non-null JNI handles for this frame.
        let len = unsafe { get_len(env, arr) };
        // SAFETY: immediate exception check per JNI contract.
        if unsafe { exception_check(env) } {
            // SAFETY: clears pending exception raised by `GetArrayLength`.
            unsafe { exception_clear(env) };
            return false;
        }
        if len < count {
            return false;
        }
        if count > 0 {
            // SAFETY: `values` holds `count` readable `f32` elements and `0..count` fits in `arr`.
            unsafe { set_region(env, arr, 0, count, values.as_ptr()) };
            // SAFETY: immediate exception check per JNI contract.
            if unsafe { exception_check(env) } {
                // SAFETY: clears pending exception raised by `SetFloatArrayRegion`.
                unsafe { exception_clear(env) };
                return false;
            }
        }
        true
    }

    /// Allocate a Java `String[]` via UTF-16 `NewString` (immune to Modified-UTF-8 CheckJNI).
    ///
    /// # Safety
    /// `env` must be a valid JNI environment pointer for the current thread.
    // SAFETY: caller guarantees `env` is a valid `JNIEnv*` for the current thread.
    pub unsafe fn build_string_array(env: *mut JNIEnv, rows: &[String]) -> JObjectArray {
        type FindClassFn = unsafe extern "system" fn(*mut JNIEnv, *const c_char) -> JClass;
        type NewArrayFn =
            unsafe extern "system" fn(*mut JNIEnv, JSize, JClass, JObject) -> JObjectArray;
        type NewStringFn = unsafe extern "system" fn(*mut JNIEnv, *const JChar, JSize) -> JString;
        type SetElemFn = unsafe extern "system" fn(*mut JNIEnv, JObjectArray, JSize, JObject);

        // SAFETY: `env` is valid for this thread (null guarded in `slot`); slots 6, 172, 163, 174 are verified `< 233`.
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
        // SAFETY: slot 174 matches `void (*SetObjectArrayElement)(JNIEnv*, jobjectArray, jsize, jobject)`.
        let set_elem: SetElemFn = unsafe { core::mem::transmute(set_elem_fp) };

        // SAFETY: `env` is valid, `c"java/lang/String"` is a static NUL-terminated descriptor, and `find_class` matches slot 6.
        let string_cls = unsafe { find_class(env, c"java/lang/String".as_ptr()) };
        // SAFETY: `env` is a valid `JNIEnv*`; checks pending exception raised by `FindClass`.
        if string_cls.is_null() || unsafe { exception_check(env) } {
            // SAFETY: `env` is valid; clears any `FindClass` exception before releasing `string_cls` (null ignored).
            unsafe {
                exception_clear(env);
                delete_local_ref(env, string_cls);
            }
            return ptr::null_mut();
        }
        let Ok(count) = JSize::try_from(rows.len()) else {
            // SAFETY: `env` is valid and `string_cls` is a live non-null local `jclass` ref from `FindClass` in this frame.
            unsafe { delete_local_ref(env, string_cls) };
            return ptr::null_mut();
        };
        // SAFETY: `env` is valid, `count >= 0`, `string_cls` is a live `jclass`, and null init zero-fills elements.
        let array = unsafe { new_array(env, count, string_cls, ptr::null_mut()) };
        // SAFETY: `env` is valid and `string_cls` is a live local `jclass` ref no longer needed after `NewObjectArray`.
        unsafe { delete_local_ref(env, string_cls) };
        // SAFETY: `env` is a valid `JNIEnv*`; checks pending exception raised by `NewObjectArray`.
        if array.is_null() || unsafe { exception_check(env) } {
            // SAFETY: `env` is valid; clears any `NewObjectArray` exception before releasing `array` (null ignored).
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
            // SAFETY: `env` is valid and `utf16` outlives the call with `char_len >= 0` UTF-16 units (`NewString`, slot 163).
            let elem = unsafe { new_string(env, utf16.as_ptr(), char_len) };
            // SAFETY: `env` is a valid `JNIEnv*`; checks pending exception raised by `NewString`.
            if elem.is_null() || unsafe { exception_check(env) } {
                // SAFETY: `env` is valid; clears any `NewString` exception before releasing `elem` (null ignored).
                unsafe {
                    exception_clear(env);
                    delete_local_ref(env, elem);
                }
                continue;
            }
            // SAFETY: `env` is valid, `array` has length `count` with `0 <= jidx < count`, and `elem` is a live local `jstring` deleted unconditionally below.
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
    hybrid_host: AndroidHybridSurfaceHost,
    window_id: WindowId,
    session_id: u64,
    app: WorkbenchApp,
    theme_provider: ThemeProvider,
    last_dynamic_accent: Option<[u8; 4]>,
    metrics: ViewportMetrics,
    route_stack: RouteStack,
    scroll_offsets: Vec<(u64, i32)>,
    last_signature: StateSignature,
    prev_ax_nodes: BTreeSet<NodeId>,
    editor: AndroidEditorBuffer,
    search_query: String,
    search_query_dirty: bool,
    started: Instant,
    last_present: Instant,
}

/// Persistent process-level state surviving `surfaceDestroyed -> surfaceCreated`.
struct HostRuntime {
    lifecycle: WindowLifecycleState,
    host: Option<HostState>,
    hybrid_bridge_attached: bool,
    hybrid_bridge: Arc<HostHybridQueueBridge>,
    clipboard_bridge: Arc<HostClipboardQueueBridge>,
    next_session_id: u64,
    snapshot_slot: SessionSnapshotSlot,
    display_dpr: f32,
    pending_events: Vec<NativeEvent>,
    pending_safe_area: Option<AndroidSafeInsets>,
    pending_fold_posture: Option<FoldPosture>,
    pending_env: Vec<AndroidEnvironmentEvent>,
    pending_session_events: Vec<SessionEvent>,
    dirty: bool,
    failed: bool,
}

impl HostRuntime {
    fn new() -> Self {
        Self {
            lifecycle: WindowLifecycleState::new(),
            host: None,
            hybrid_bridge_attached: false,
            hybrid_bridge: Arc::new(HostHybridQueueBridge::new()),
            clipboard_bridge: Arc::new(HostClipboardQueueBridge::new()),
            next_session_id: 1,
            snapshot_slot: SessionSnapshotSlot::new(),
            display_dpr: 1.0,
            pending_events: Vec::new(),
            pending_safe_area: None,
            pending_fold_posture: None,
            pending_env: Vec::new(),
            pending_session_events: Vec::new(),
            dirty: false,
            failed: false,
        }
    }
}

fn capture_snapshot(host: &HostState) -> Option<SessionStateSnapshot> {
    let payload = HostPayload {
        mobile_tab: host.app.mobile_tab(),
        command_palette_open: host.app.command_palette_open(),
        search_query: host.search_query.clone(),
        route_stack: host.route_stack.to_entries(),
    };
    let payload_json = match payload.encode_json() {
        Ok(json) => json,
        Err(err) => {
            e2e_log(&format!("e2e_snapshot_err {err:?}"));
            return None;
        }
    };
    Some(SessionStateSnapshot {
        session_id: host.session_id,
        route_path: host.app.router_hash(),
        focus_node_raw: host.app.shell_focus().map(pack_node_id),
        scroll_offsets: host.scroll_offsets.clone(),
        payload_json,
    })
}

fn apply_route_hash(
    host: &mut HostState,
    hash: &str,
    live_safe_area: SafeAreaInsets,
    live_fold_posture: FoldPosture,
) -> Result<(), FormaError> {
    let prev_tab = host.app.mobile_tab();
    let prev_palette = host.app.command_palette_open();
    let prev_search = host.search_query.clone();
    let next_app = rebuild_app_for_route(
        hash,
        host.metrics,
        live_safe_area,
        live_fold_posture,
        prev_tab,
        prev_palette,
        &prev_search,
        host.theme_provider.appearance(),
        host.last_dynamic_accent,
    )?;
    let (app_w, app_h) = next_app.dimensions();
    host.app = next_app;
    host.metrics = host.metrics.with_app_logical_size(app_w, app_h);
    Ok(())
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
// SAFETY: `window` must guard a live `ANativeWindow*` reference for the full duration of this call.
unsafe fn bind_acquired_window(
    rt: &mut HostRuntime,
    window: &NativeWindowGuard,
    hint_width: u32,
    hint_height: u32,
) {
    let raw_window = window.as_ptr();
    // SAFETY: `window: &NativeWindowGuard` keeps the `ANativeWindow*` alive for this call (and `window_handle_from_raw` rejects null).
    let handle = unsafe { window_handle_from_raw(raw_window.cast()) };
    match rt.lifecycle.on_init_window(handle) {
        LifecycleAction::BindWindow(_) => {
            // Preserve the active session snapshot before replacing any prior surface.
            let _ = rt
                .snapshot_slot
                .detach_and_save(|| rt.host.as_ref().and_then(capture_snapshot));
            drop(rt.host.take());
            match boot(rt, raw_window, hint_width, hint_height) {
                Ok(booted) => {
                    let _ = rt.snapshot_slot.attach_and_snapshot();
                    rt.snapshot_slot.clear_snapshot();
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
            let _ = rt
                .snapshot_slot
                .detach_and_save(|| rt.host.as_ref().and_then(capture_snapshot));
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
    let mut metrics = ViewportMetrics::from_display_and_dpr(raw_w, raw_h, rt.display_dpr);
    e2e_log(&format!(
        "e2e_display {}x{} logical {}x{} render {}x{} dpr={:.3}",
        metrics.display_width,
        metrics.display_height,
        metrics.logical_width,
        metrics.logical_height,
        metrics.render_width,
        metrics.render_height,
        metrics.dpr
    ));

    let mut surface = AndroidSurface::new();
    // SAFETY: `window` is non-null and kept alive until `ANativeWindow_release` after this call.
    let handle = unsafe { window_handle_from_raw(window.cast()) }.ok_or_else(|| {
        FormaError::InvalidOperation {
            reason: String::from("ANativeWindow handle is null"),
        }
    })?;
    surface.attach_window(handle)?;
    let clipboard_bridge: Arc<dyn forma_platform::android::AndroidClipboardBridge> =
        Arc::clone(&rt.clipboard_bridge) as _;
    surface.set_clipboard_bridge(Some(clipboard_bridge));
    if let Some(insets) = rt.pending_safe_area {
        surface.set_safe_area(insets);
    }
    let fold_posture = rt.pending_fold_posture.unwrap_or_default();
    let _ = surface.set_fold_posture(fold_posture);
    for env_event in rt.pending_env.drain(..) {
        surface.push_environment_event(env_event);
    }

    let window_id = surface.open(
        &WindowSpec::new(
            "FormaUI Workbench v2",
            metrics.render_width,
            metrics.render_height,
        )
        .with_scale(metrics.dpr),
    )?;

    let safe_area = safe_area_from_android(rt.pending_safe_area);
    let restore = rt.snapshot_slot.snapshot();
    let (app, session_id, search_query, route_stack, scroll_offsets) = if let Some(snap) = restore {
        let mut app = match WorkbenchApp::from_router_hash(
            &snap.route_path,
            metrics.logical_width,
            metrics.logical_height,
        ) {
            Ok(restored) => restored,
            Err(err) => {
                e2e_log(&format!("e2e_restore_fallback {err:?}"));
                WorkbenchApp::new_for_platform(
                    Platform::Android,
                    metrics.logical_width,
                    metrics.logical_height,
                    safe_area,
                )?
            }
        };
        app.set_surface_scale(metrics.render_width, metrics.render_height, metrics.dpr)?;
        app.set_safe_area(safe_area)?;
        app.set_fold_posture(fold_posture)?;
        let (query, stack) = match HostPayload::decode_json(&snap.payload_json) {
            Some(payload) => {
                app.set_mobile_tab(payload.mobile_tab)?;
                if app.command_palette_open() != payload.command_palette_open {
                    app.toggle_command_palette()?;
                }
                if !payload.search_query.is_empty() {
                    app.set_search_query(&payload.search_query)?;
                }
                let stack = RouteStack::from_entries(payload.route_stack, app.router_hash());
                (payload.search_query, stack)
            }
            None => (String::new(), RouteStack::new(app.router_hash())),
        };
        (app, snap.session_id, query, stack, snap.scroll_offsets)
    } else {
        let mut app = WorkbenchApp::new_for_platform(
            Platform::Android,
            metrics.logical_width,
            metrics.logical_height,
            safe_area,
        )?;
        app.set_surface_scale(metrics.render_width, metrics.render_height, metrics.dpr)?;
        app.set_fold_posture(fold_posture)?;
        let sid = rt.next_session_id;
        rt.next_session_id = rt.next_session_id.saturating_add(1).max(1);
        let stack = RouteStack::new(app.router_hash());
        (app, sid, String::new(), stack, Vec::new())
    };
    let (app_w, app_h) = app.dimensions();
    metrics = metrics.with_app_logical_size(app_w, app_h);

    let mut theme_provider = ThemeProvider::new(
        Platform::Android,
        ColorScheme::Light,
        ContrastMode::Standard,
    );
    let mut last_dynamic_accent = None;
    let boot_env_events = surface.take_environment_events();
    let mut app = app;
    let _ = apply_android_env_to_app(
        &mut theme_provider,
        &mut last_dynamic_accent,
        &mut app,
        &boot_env_events,
    )?;

    let now = Instant::now();
    let placeholder_sig = StateSignature::from_app(&app);
    let mut hybrid_host = AndroidHybridSurfaceHost::new();
    if rt.hybrid_bridge_attached {
        let hybrid_bridge: Arc<dyn forma_platform::android::hybrid::AndroidHybridJniBridge> =
            Arc::clone(&rt.hybrid_bridge) as _;
        hybrid_host.attach_jni_bridge(hybrid_bridge);
    }
    let mut editor = AndroidEditorBuffer::new();
    editor.replace_all(&search_query);
    let mut host = HostState {
        surface,
        hybrid_host,
        window_id,
        session_id,
        app,
        theme_provider,
        last_dynamic_accent,
        metrics,
        route_stack,
        scroll_offsets,
        last_signature: placeholder_sig,
        prev_ax_nodes: BTreeSet::new(),
        editor,
        search_query,
        search_query_dirty: false,
        started: now,
        last_present: now,
    };

    for event in std::mem::take(&mut rt.pending_session_events) {
        if let Some(prev_hash) = apply_session_event(&mut host.route_stack, event) {
            apply_route_hash(&mut host, &prev_hash, safe_area, fold_posture)?;
        }
    }

    let frame = host.app.render_frame()?;
    host.surface.present_frame(
        host.window_id,
        PresentFrame::CpuPixels {
            pixels: Arc::new(frame),
            damage: Vec::new(),
        },
    )?;

    host.last_signature = StateSignature::from_app(&host.app);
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
    let live = el.live_region.as_u8();
    let relations = el
        .relations
        .iter()
        .map(|(k, target)| format!("{}:{}", k.as_u8(), target >> 32))
        .collect::<Vec<_>>()
        .join(",");
    let agent_actions = el
        .agent_actions
        .iter()
        .map(|(n, _, risk)| {
            let safe_n = n.replace(['\t', '\n', '\r', ',', ':'], "_");
            format!("{safe_n}:{}", risk.as_u8())
        })
        .collect::<Vec<_>>()
        .join(",");
    Some(format!(
        "{index}\t{}\t{left}\t{top}\t{right}\t{bottom}\t{}\t{clean_name}\t{live}\t{relations}\t{agent_actions}",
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
        // SAFETY: `window` is a live `NativeWindowGuard` acquired from `ANativeWindow_fromSurface` above and borrowed across this call.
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
                let mut metrics = ViewportMetrics::from_display_and_dpr(dw, dh, rt.display_dpr);
                host.surface
                    .resize(metrics.render_width, metrics.render_height);
                if let Err(err) = host.app.set_surface_scale(
                    metrics.render_width,
                    metrics.render_height,
                    metrics.dpr,
                ) {
                    e2e_log(&format!("e2e_scale_err {err:?}"));
                }
                let (app_w, app_h) = host.app.dimensions();
                metrics = metrics.with_app_logical_size(app_w, app_h);
                host.metrics = metrics;
                rt.dirty = true;
                e2e_log(&format!(
                    "e2e_display {}x{} logical {}x{} render {}x{} dpr={:.3}",
                    host.metrics.display_width,
                    host.metrics.display_height,
                    host.metrics.logical_width,
                    host.metrics.logical_height,
                    host.metrics.render_width,
                    host.metrics.render_height,
                    host.metrics.dpr
                ));
            }
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnDisplayDensity(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    density: f32,
) {
    catch_jni(c"e2e_panic nativeOnDisplayDensity", (), || {
        if !density.is_finite() || density <= 0.0 {
            return;
        }
        let eff = sanitize_dpr(density);
        let _ = with_runtime(|rt| {
            if (rt.display_dpr - eff).abs() <= f32::EPSILON {
                return;
            }
            rt.display_dpr = eff;
            if let Some(host) = rt.host.as_mut()
                && (host.metrics.dpr - eff).abs() > f32::EPSILON
            {
                let metrics = ViewportMetrics::from_display_and_dpr(
                    host.metrics.display_width,
                    host.metrics.display_height,
                    eff,
                );
                // Physical px are unchanged; skip `surface.resize` to avoid spurious Resized events.
                match host
                    .app
                    .set_surface_scale(metrics.render_width, metrics.render_height, eff)
                {
                    Ok(()) => {
                        let (app_w, app_h) = host.app.dimensions();
                        host.metrics = metrics.with_app_logical_size(app_w, app_h);
                        rt.dirty = true;
                        e2e_log(&format!("e2e_dpr value={eff:.3}"));
                    }
                    Err(err) => {
                        e2e_log(&format!("e2e_dpr_err {err:?}"));
                    }
                }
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
            let saved = rt
                .snapshot_slot
                .detach_and_save(|| rt.host.as_ref().and_then(capture_snapshot));
            drop(rt.host.take());
            e2e_log(&format!("e2e_term_window dropped saved={saved}"));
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
            // Drain IME and drag-drop FIFOs every frame in strict arrival order.
            let mut search_changed = flush_ime_events(host);
            if host.search_query_dirty {
                host.search_query_dirty = false;
                search_changed = true;
            }
            for drag in host.surface.drain_drag_drop_events() {
                e2e_log(&format!("e2e_drag_drop {drag:?}"));
                rt.dirty = true;
            }
            let env_events = host.surface.take_environment_events();
            let batches = split_native_events_chronological(&drained);
            let had_inputs = !batches.is_empty();
            let step: Result<bool, FormaError> = (|| {
                let env_changed = apply_android_env_to_app(
                    &mut host.theme_provider,
                    &mut host.last_dynamic_accent,
                    &mut host.app,
                    &env_events,
                )?;
                if env_changed {
                    rt.dirty = true;
                }
                if had_inputs {
                    let mut legacy_count = 0usize;
                    let mut ext_count = 0usize;
                    for batch in &batches {
                        match batch {
                            NativeInputBatch::Legacy(inputs) => legacy_count += inputs.len(),
                            NativeInputBatch::Extended(extended) => ext_count += extended.len(),
                        }
                    }
                    e2e_log(&format!(
                        "e2e_input runs={} n={legacy_count} ext={ext_count} {batches:?}",
                        batches.len()
                    ));
                    for batch in &batches {
                        match batch {
                            NativeInputBatch::Legacy(inputs) => {
                                host.app.dispatch_shell_frame_inputs(inputs, &[])?;
                            }
                            NativeInputBatch::Extended(extended) => {
                                host.app.dispatch_shell_frame_inputs(&[], extended)?;
                            }
                        }
                    }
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
                        if sig.router_hash != host.last_signature.router_hash {
                            host.route_stack.push_if_changed(sig.router_hash.clone());
                        }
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

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnMotion(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    action: i32,
    pointer_ids: jni::JIntArray,
    tool_types: jni::JIntArray,
    xs: jni::JFloatArray,
    ys: jni::JFloatArray,
    pressures: jni::JFloatArray,
    tilts: jni::JFloatArray,
    orientations: jni::JFloatArray,
    meta_state: i32,
) {
    catch_jni(c"e2e_panic nativeOnMotion", (), || {
        if !(0..=4).contains(&action) {
            return;
        }
        // SAFETY: `env` and all array arguments are live JNI handles for this call frame.
        let (Some(ids), Some(tools), Some(px), Some(py), Some(pr), Some(tl), Some(or)) = (unsafe {
            (
                jni::read_int_array(env, pointer_ids, MAX_MOTION_POINTERS),
                jni::read_int_array(env, tool_types, MAX_MOTION_POINTERS),
                jni::read_float_array(env, xs, MAX_MOTION_POINTERS),
                jni::read_float_array(env, ys, MAX_MOTION_POINTERS),
                jni::read_float_array(env, pressures, MAX_MOTION_POINTERS),
                jni::read_float_array(env, tilts, MAX_MOTION_POINTERS),
                jni::read_float_array(env, orientations, MAX_MOTION_POINTERS),
            )
        }) else {
            return;
        };
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            let events = translate_android_motion_samples(
                host.window_id,
                action,
                &ids,
                &tools,
                &px,
                &py,
                &pr,
                &tl,
                &or,
                meta_state,
                host.metrics,
            );
            if events.is_empty() {
                return;
            }
            if matches!(action, 0 | 2 | 3) {
                let first_pid = ids.first().copied().unwrap_or(-1);
                e2e_log(&format!(
                    "e2e_motion action={action} count={} pid={first_pid}",
                    events.len()
                ));
            }
            // Preserve strict FIFO ordering against any earlier `push_touch_event` calls while bounding queue growth.
            let prior = host.surface.take_native_events();
            push_pending_events_bounded(
                &mut rt.pending_events,
                prior.into_iter().chain(events),
                MAX_PENDING_NATIVE_EVENTS,
            );
            rt.dirty = true;
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnScroll(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    raw_x: f32,
    raw_y: f32,
    hscroll: f32,
    vscroll: f32,
    meta_state: i32,
) {
    catch_jni(c"e2e_panic nativeOnScroll", (), || {
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            let Some(ev) = translate_android_scroll(
                host.window_id,
                raw_x,
                raw_y,
                hscroll,
                vscroll,
                meta_state,
                host.metrics,
            ) else {
                return;
            };
            let prior = host.surface.take_native_events();
            push_pending_events_bounded(
                &mut rt.pending_events,
                prior.into_iter().chain(std::iter::once(ev)),
                MAX_PENDING_NATIVE_EVENTS,
            );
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
            // Keep `host.editor` and `host.search_query` synced on hardware/IME backspace.
            if pressed != 0 && keycode == 67 {
                let _ = flush_ime_events(host);
                if host.editor.delete_backward() {
                    host.search_query = host.editor.text().to_owned();
                    host.search_query_dirty = true;
                    rt.dirty = true;
                }
            }
            push_pending_events_bounded(
                &mut rt.pending_events,
                before.into_iter().chain(after),
                MAX_PENDING_NATIVE_EVENTS,
            );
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
        // SAFETY: `env` and `text` are active JNI parameters for `nativeOnTextInput` (`read_jstring_with_limit` null-checks both).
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
        // SAFETY: `env` and `text` are active JNI parameters for `nativeOnComposition` (`read_jstring_with_limit` null-checks both).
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
                match host.app.set_safe_area(safe_area_from_android(Some(insets))) {
                    Ok(()) => {
                        rt.dirty = true;
                    }
                    Err(err) => {
                        e2e_log(&format!("e2e_safe_area_err {err:?}"));
                    }
                }
            }
            e2e_log(&format!(
                "e2e_safe_area top={top:.1} right={right:.1} bottom={bottom:.1} left={left:.1}"
            ));
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnFoldPosture(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    is_foldable: u8,
    state: i32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    catch_jni(c"e2e_panic nativeOnFoldPosture", (), || {
        let Some(posture) = fold_posture_from_jni(is_foldable != 0, state, x, y, width, height)
        else {
            return;
        };
        let _ = with_runtime(|rt| {
            rt.pending_fold_posture = Some(posture);
            if let Some(host) = rt.host.as_mut() {
                if let Err(err) = host.surface.set_fold_posture(posture) {
                    e2e_log(&format!("e2e_fold_surface_err {err:?}"));
                }
                match host.app.set_fold_posture(posture) {
                    Ok(()) => {
                        rt.dirty = true;
                    }
                    Err(err) => {
                        e2e_log(&format!("e2e_fold_posture_err {err:?}"));
                    }
                }
            }
            e2e_log(&format!(
                "e2e_fold_posture foldable={} state={state} x={x:.1} y={y:.1} w={width:.1} h={height:.1}",
                posture.is_foldable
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
                let popped = apply_session_event(&mut host.route_stack, SessionEvent::NavigateBack);
                let did_pop = popped.is_some();
                if let Some(prev_hash) = popped {
                    if let Err(err) = apply_route_hash(
                        host,
                        &prev_hash,
                        safe_area_from_android(rt.pending_safe_area),
                        rt.pending_fold_posture.unwrap_or_default(),
                    ) {
                        e2e_log(&format!("e2e_back_err {err:?}"));
                    } else {
                        rt.dirty = true;
                    }
                }
                e2e_log(&format!(
                    "e2e_back count={count} depth={} popped={did_pop}",
                    host.route_stack.depth()
                ));
            } else {
                if rt.pending_session_events.len() < MAX_PENDING_SESSION_EVENTS {
                    rt.pending_session_events.push(SessionEvent::NavigateBack);
                }
                e2e_log(&format!(
                    "e2e_back count={}",
                    rt.pending_session_events.len()
                ));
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
                        let prior = host.surface.take_native_events();
                        push_pending_events_bounded(
                            &mut rt.pending_events,
                            prior.into_iter().chain([
                                NativeEvent::PointerPressed {
                                    id: host.window_id,
                                    x: cx,
                                    y: cy,
                                },
                                NativeEvent::PointerReleased {
                                    id: host.window_id,
                                    x: cx,
                                    y: cy,
                                },
                            ]),
                            MAX_PENDING_NATIVE_EVENTS,
                        );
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
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeSetHybridBridgeAttached(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    attached: jni::JBoolean,
) {
    catch_jni(c"e2e_panic nativeSetHybridBridgeAttached", (), || {
        let is_attached = attached != 0;
        let _ = with_runtime(|rt| {
            rt.hybrid_bridge_attached = is_attached;
            if let Some(host) = rt.host.as_mut() {
                if is_attached {
                    let hybrid_bridge: Arc<
                        dyn forma_platform::android::hybrid::AndroidHybridJniBridge,
                    > = Arc::clone(&rt.hybrid_bridge) as _;
                    host.hybrid_host.attach_jni_bridge(hybrid_bridge);
                } else {
                    host.hybrid_host.detach_jni_bridge();
                }
            }
        });
    });
}

fn flush_ime_events(host: &mut HostState) -> bool {
    let mut changed = false;
    for event in host.surface.take_ime_events() {
        match event {
            ImeEvent::Begin => {}
            ImeEvent::Preedit(text) => {
                host.editor.set_composing_text(&text, 1);
            }
            ImeEvent::Commit(text) => {
                let prev = host.editor.text().to_owned();
                host.editor.commit_text(&text, 1);
                if host.editor.text() != prev {
                    host.search_query = host.editor.text().to_owned();
                    changed = true;
                    e2e_log(&format!(
                        "e2e_ime len={} query={}",
                        text.len(),
                        host.search_query
                    ));
                }
            }
            ImeEvent::Cancel => {
                host.editor.cancel_composing_text();
            }
        }
    }
    changed
}

/// Every UTF-16 unit encodes to >= 1 UTF-8 byte, so `MAX_CLIPBOARD_BYTES` UTF-16 units is
/// an exact upper bound for valid 4 MiB clipboard strings before UTF-8 byte validation runs.
const MAX_CLIPBOARD_JNI_UTF16_LEN: i32 = forma_kernel::MAX_CLIPBOARD_BYTES as i32;

// SAFETY: `env` must be a valid `JNIEnv*` for this frame; each non-null `plain_text`, `html`, or `uris` must be a valid frame-local JNI handle.
unsafe fn read_optional_clipboard_payload(
    env: *mut jni::JNIEnv,
    plain_text: jni::JString,
    html: jni::JString,
    uris: jni::JObjectArray,
) -> Option<forma_kernel::ClipboardPayload> {
    let plain = if plain_text.is_null() {
        None
    } else {
        // SAFETY: `env` and non-null `plain_text` are valid JNI handles for this call.
        Some(unsafe { jni::read_jstring_with_limit(env, plain_text, MAX_CLIPBOARD_JNI_UTF16_LEN) }?)
    };
    let html_val = if html.is_null() {
        None
    } else {
        // SAFETY: `env` and non-null `html` are valid JNI handles for this call.
        Some(unsafe { jni::read_jstring_with_limit(env, html, MAX_CLIPBOARD_JNI_UTF16_LEN) }?)
    };
    let file_uris = if uris.is_null() {
        Vec::new()
    } else {
        // SAFETY: `env` and non-null `uris` are valid JNI handles for this call.
        unsafe { jni::read_string_array(env, uris) }?
    };
    let payload = forma_kernel::ClipboardPayload {
        plain_text: plain,
        html: html_val,
        image_rgba: None,
        file_uris,
    };
    validate_android_clipboard_payload(&payload).ok()?;
    Some(payload)
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnClipboardSnapshot(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    plain_text: jni::JString,
    html: jni::JString,
    uris: jni::JObjectArray,
) {
    catch_jni(c"e2e_panic nativeOnClipboardSnapshot", (), || {
        // SAFETY: `env` and JNI arguments are live for this call frame.
        let Some(payload) =
            (unsafe { read_optional_clipboard_payload(env, plain_text, html, uris) })
        else {
            return;
        };
        let _ = with_runtime(|rt| {
            let _ = rt.clipboard_bridge.update_snapshot(payload);
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeDrainClipboardOps(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
) -> jni::JObjectArray {
    catch_jni(
        c"e2e_panic nativeDrainClipboardOps",
        ptr::null_mut(),
        || {
            let rows = with_runtime(|rt| rt.clipboard_bridge.drain_formatted()).unwrap_or_default();
            // SAFETY: `env` is valid for the active JNI call and reuses verified `jni::build_string_array`.
            unsafe { jni::build_string_array(env, &rows) }
        },
    )
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnDragDrop(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    kind: i32,
    raw_x: f32,
    raw_y: f32,
    plain_text: jni::JString,
    html: jni::JString,
    uris: jni::JObjectArray,
) {
    catch_jni(c"e2e_panic nativeOnDragDrop", (), || {
        if !raw_x.is_finite() || !raw_y.is_finite() || !(0..=3).contains(&kind) {
            return;
        }
        let enter_items = if kind == 0 {
            if uris.is_null() {
                Vec::new()
            } else {
                // SAFETY: `env` and non-null `uris` are live JNI handles for this call frame.
                let Some(items) = (unsafe { jni::read_string_array(env, uris) }) else {
                    return;
                };
                items
            }
        } else {
            Vec::new()
        };
        let drop_payload = if kind == 2 {
            // SAFETY: `env` and JNI handles are live for this call frame.
            let Some(p) = (unsafe { read_optional_clipboard_payload(env, plain_text, html, uris) })
            else {
                return;
            };
            p
        } else {
            forma_kernel::ClipboardPayload::default()
        };
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            let (x, y) = host.metrics.screen_to_logical(raw_x, raw_y);
            let ev = match kind {
                0 => forma_kernel::DragDropEvent::Enter(enter_items, x, y),
                1 => forma_kernel::DragDropEvent::Over(x, y),
                2 => forma_kernel::DragDropEvent::Drop(drop_payload, x, y),
                3 => forma_kernel::DragDropEvent::Leave,
                _ => return,
            };
            if host.surface.push_drag_drop_event(ev).is_ok() {
                rt.dirty = true;
            }
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnSetComposingRegion(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    start_utf16: i32,
    end_utf16: i32,
) {
    catch_jni(c"e2e_panic nativeOnSetComposingRegion", (), || {
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            if flush_ime_events(host) {
                host.search_query_dirty = true;
                rt.dirty = true;
            }
            host.editor.set_composing_region(start_utf16, end_utf16);
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnDeleteSurrounding(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    before_utf16: i32,
    after_utf16: i32,
) {
    catch_jni(c"e2e_panic nativeOnDeleteSurrounding", (), || {
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            let flushed = flush_ime_events(host);
            let (del_b, del_a) = host
                .editor
                .delete_surrounding_utf16(before_utf16.max(0), after_utf16.max(0));
            if flushed || del_b > 0 || del_a > 0 {
                host.search_query = host.editor.text().to_owned();
                host.search_query_dirty = true;
                rt.dirty = true;
            }
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnSetSelection(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    start_utf16: i32,
    end_utf16: i32,
) {
    catch_jni(c"e2e_panic nativeOnSetSelection", (), || {
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            if flush_ime_events(host) {
                host.search_query_dirty = true;
                rt.dirty = true;
            }
            host.editor.set_selection(start_utf16, end_utf16);
        });
    });
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeOnEditorAction(
    _env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    action_id: i32,
) {
    catch_jni(c"e2e_panic nativeOnEditorAction", (), || {
        // IME_ACTION_GO = 2, IME_ACTION_SEARCH = 3, IME_ACTION_DONE = 6.
        if !matches!(action_id, 2 | 3 | 6) {
            return;
        }
        let _ = with_runtime(|rt| {
            let Some(host) = rt.host.as_mut() else {
                return;
            };
            let before = host.surface.take_native_events();
            // AKEYCODE_ENTER = 66.
            host.surface.push_key_event(host.window_id, 66, false, true);
            host.surface
                .push_key_event(host.window_id, 66, false, false);
            let after = host.surface.take_native_events();
            push_pending_events_bounded(
                &mut rt.pending_events,
                before.into_iter().chain(after),
                MAX_PENDING_NATIVE_EVENTS,
            );
            rt.dirty = true;
        });
    });
}

// SAFETY: JNI entrypoint invoked by Android ART with a valid `JNIEnv*` and `jfloatArray` handle.
#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeReadImeCursorRect(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
    out4: jni::JFloatArray,
) -> jni::JBoolean {
    catch_jni(c"e2e_panic nativeReadImeCursorRect", 0, || {
        if env.is_null() || out4.is_null() {
            return 0;
        }
        let rect = with_runtime(|rt| {
            let host = rt.host.as_ref()?;
            let cursor = host.app.shell_ime_cursor_rect()?;
            ime_cursor_rect_to_screen(cursor, host.metrics)
        })
        .flatten();
        let Some(values) = rect else {
            return 0;
        };
        // SAFETY: `env` and non-null `out4` are valid JNI handles for this call; `values` has 4 stack floats.
        u8::from(unsafe { jni::write_float_array(env, out4, &values) })
    })
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_com_formaui_e2e_FormaSurfaceView_nativeDrainHybridOps(
    env: *mut jni::JNIEnv,
    _cls: jni::JClass,
) -> jni::JObjectArray {
    catch_jni(c"e2e_panic nativeDrainHybridOps", ptr::null_mut(), || {
        let rows = with_runtime(|rt| rt.hybrid_bridge.drain_formatted()).unwrap_or_default();
        // SAFETY: `env` is valid for the active JNI call and reuses verified `jni::build_string_array` slots.
        unsafe { jni::build_string_array(env, &rows) }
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
                rt.hybrid_bridge_attached = false;
                if let Some(host) = rt.host.as_mut() {
                    host.hybrid_host.detach_jni_bridge();
                    host.surface.set_clipboard_bridge(None);
                }
                rt.hybrid_bridge.clear();
                rt.clipboard_bridge.clear();
                drop(rt.host.take());
            }
        });
        e2e_log("e2e_exit");
    });
}

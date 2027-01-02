//! Sound C-ABI bridge over [`crate`] for HarmonyOS `OH_NativeXComponent`.
//!
//! Isolated in its own module so `src/lib.rs` remains strictly `#![deny(unsafe_code)]`.
//! `release` and `release-small` build with `panic = "abort"` and `discard-eh.lds` to stay within
//! the `2,500,000 B` stripped `.so` budget (empirically, `panic = "unwind"` measured `2,961,960 B`
//! in Wave 43). Zero unwind-catching wrappers exist here; all recoverable errors map via explicit
//! `Result -> i32`/`i64` negative error codes (`-1..-5`, `-7`, `-10`), and code `-6` is retired
//! (do not renumber `-7` or `-10`). `bindings/forma-ohos-napi` enforces `clippy::unwrap_used`,
//! `clippy::expect_used`, and `clippy::panic` as `deny`; unexpected panics from transitive
//! dependencies (`std` OOM, `parley`, `vello_cpu`) abort cleanly in `release`/`release-small`
//! rather than unwinding across `extern "C"`.
//! All functions check pointers, lengths, and integer conversions strictly, returning negative
//! status codes on error.

#![allow(unsafe_code)]

use std::ptr;
use std::slice;
use std::sync::{Arc, Mutex, PoisonError};

use forma_kernel::{
    ColorScheme, ContrastMode, FormaError, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_IMAGE_DIM,
    MAX_CLIPBOARD_URI_BYTES, MAX_TOUCH_POINTS,
};
use forma_platform::harmonyos::desktop_2in1::OhosCreateWindowConfig;
use forma_platform::harmonyos::pc_ffi::{
    OhosPcWindowHooks, clear_pc_window_hooks, register_pc_window_hooks,
};
use forma_platform::harmonyos::{
    HarmonyFormFactor, MAX_CONTINUITY_BYTES, MAX_LOCALE_TAG_LEN, OhosTouchPoint,
    map_ohos_a11y_action, validate_bcp47_locale, validate_ime_commit_v3,
};
use forma_runtime::ThemeAppearance;

const ERR_NULL_PTR: i32 = -1;
const ERR_INVALID_ARG: i32 = -2;
const ERR_BUFFER_TOO_SMALL: i32 = -3;
const ERR_RUNTIME: i32 = -4;
const ERR_OVERFLOW: i32 = -5;
// Code -6 is retired (former panic status before Wave 43 Branch B); keep -7/-10 unchanged for ABI stability.
const ERR_INVALID_UTF8: i32 = -7;

/// Current `forma-ohos-napi` C-ABI version (`SPEC-V5-02-R1`).
pub const FORMA_OHOS_ABI_VERSION: u32 = 3;
/// Error code returned when a host requests an unsupported C-ABI version.
pub const FORMA_OHOS_ERR_ABI_MISMATCH: i32 = -10;

/// HarmonyOS form factor discriminants for C-ABI v3 (`0 = Mobile`, `1 = Pc2In1`).
#[repr(u32)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum FormaOhosFormFactor {
    /// Mobile phone/tablet form factor (`Platform::HarmonyMobile`).
    Mobile = 0,
    /// HarmonyOS PC 2-in-1 desktop form factor (`Platform::HarmonyPc`).
    Pc2In1 = 1,
}

/// 16 bytes, align 4, zero implicit padding.
/// `form_factor`: `0=Mobile`, `1=Pc2In1`; `dark`: `0|1`;
/// `contrast_mode`: `0=Standard`, `1=High`, `2=ForcedColors`; `reduced_motion`: `0|1`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct FormaOhosAppearance {
    /// Encoded [`FormaOhosFormFactor`] (`0` or `1`).
    pub form_factor: u32,
    /// Dark color scheme flag (`0` = light, `1` = dark).
    pub dark: u32,
    /// Encoded [`ContrastMode`] (`0=Standard`, `1=High`, `2=ForcedColors`).
    pub contrast_mode: u32,
    /// Reduced-motion accessibility flag (`0` or `1`).
    pub reduced_motion: u32,
}

/// Host callback mounting a native `ArkUI_NodeContent` view at the requested geometry.
pub type FormaOhosNodeContentMountFn = unsafe extern "C" fn(
    content_handle: u64,
    window_id: u64,
    view_id: u64,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    clip_radius: f32,
    z_order: i32,
    hidden: u8,
) -> i32;

/// Host callback syncing geometry/visibility of an existing mounted `ArkUI_NodeContent` view.
pub type FormaOhosNodeContentSyncFn = FormaOhosNodeContentMountFn;

/// Host callback unmounting a previously mounted `ArkUI_NodeContent` view.
pub type FormaOhosNodeContentUnmountFn =
    unsafe extern "C" fn(content_handle: u64, window_id: u64, view_id: u64) -> i32;

/// 20 bytes, align 4, zero implicit padding (`SPEC-V6-03-R2`).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FormaOhosTouchPoint {
    /// Unique finger/pointer contact ID.
    pub pointer_id: u32,
    /// X coordinate in render/logical space.
    pub x: f32,
    /// Y coordinate in render/logical space.
    pub y: f32,
    /// Normalized contact pressure (validated finite, clamped to `0.0..=1.0`).
    pub pressure: f32,
    /// Touch phase (`0 = down`, `1 = move`, `2 = up`, `3 = cancel`).
    pub kind: u8,
    /// Explicit padding bytes for stable 4-byte alignment.
    pub reserved: [u8; 3],
}

const _: () = {
    assert!(core::mem::size_of::<FormaOhosTouchPoint>() == 20);
    assert!(core::mem::align_of::<FormaOhosTouchPoint>() == 4);
    assert!(core::mem::offset_of!(FormaOhosTouchPoint, pointer_id) == 0);
    assert!(core::mem::offset_of!(FormaOhosTouchPoint, x) == 4);
    assert!(core::mem::offset_of!(FormaOhosTouchPoint, y) == 8);
    assert!(core::mem::offset_of!(FormaOhosTouchPoint, pressure) == 12);
    assert!(core::mem::offset_of!(FormaOhosTouchPoint, kind) == 16);
};

/// 16 bytes, align 4, zero implicit padding (`SPEC-V6-03-R2`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct FormaOhosImeCursorRect {
    /// Left edge X in logical/world coordinates.
    pub x: f32,
    /// Top edge Y in logical/world coordinates.
    pub y: f32,
    /// Cursor width in logical/world coordinates.
    pub width: f32,
    /// Cursor height in logical/world coordinates.
    pub height: f32,
}

const _: () = {
    assert!(core::mem::size_of::<FormaOhosImeCursorRect>() == 16);
    assert!(core::mem::align_of::<FormaOhosImeCursorRect>() == 4);
    assert!(core::mem::offset_of!(FormaOhosImeCursorRect, x) == 0);
    assert!(core::mem::offset_of!(FormaOhosImeCursorRect, y) == 4);
    assert!(core::mem::offset_of!(FormaOhosImeCursorRect, width) == 8);
    assert!(core::mem::offset_of!(FormaOhosImeCursorRect, height) == 12);
};

/// `3 * sizeof(usize)`, zero implicit padding. All 3 slots must be non-null to register.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct FormaOhosNodeContentHooks {
    /// Mount hook.
    pub mount: Option<FormaOhosNodeContentMountFn>,
    /// Sync hook.
    pub sync: Option<FormaOhosNodeContentSyncFn>,
    /// Unmount hook.
    pub unmount: Option<FormaOhosNodeContentUnmountFn>,
}

/// Host callback creating a native HarmonyOS PC `2in1` child window (`> 0` window ID, `<= 0` error).
///
/// `parent_id` and `display_id` use `-1` to represent `None`, or `0..=u32::MAX` when present.
pub type FormaOhosPcCreateWindowFn = unsafe extern "C" fn(
    name_ptr: *const u8,
    name_len: usize,
    window_type: i32,
    parent_id: i64,
    display_id: i64,
    decor_enabled: u8,
    title_ptr: *const u8,
    title_len: usize,
    width_px: u32,
    height_px: u32,
) -> i64;

/// Host callback destroying a previously created native HarmonyOS PC child window (`0` on success).
pub type FormaOhosPcDestroyWindowFn =
    unsafe extern "C" fn(window_id: u64, name_ptr: *const u8, name_len: usize) -> i32;

/// Host callback toggling native window decor visibility (`0` on success, `< 0` error).
pub type FormaOhosPcSetWindowDecorVisibleFn =
    unsafe extern "C" fn(window_id: i32, visible: u8) -> i32;

/// `3 * sizeof(usize)`, zero implicit padding. All 3 slots must be non-null to register.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct FormaOhosPcWindowHooks {
    /// Create-window hook.
    pub create_window: Option<FormaOhosPcCreateWindowFn>,
    /// Destroy-window hook.
    pub destroy_window: Option<FormaOhosPcDestroyWindowFn>,
    /// Set-window-decor-visible hook.
    pub set_window_decor_visible: Option<FormaOhosPcSetWindowDecorVisibleFn>,
}

const _: () = {
    assert!(core::mem::size_of::<FormaOhosPcWindowHooks>() == 3 * core::mem::size_of::<usize>());
    assert!(core::mem::align_of::<FormaOhosPcWindowHooks>() == core::mem::align_of::<usize>());
};

struct CapiPcWindowHooksBridge {
    create_window: FormaOhosPcCreateWindowFn,
    destroy_window: FormaOhosPcDestroyWindowFn,
    set_window_decor_visible: FormaOhosPcSetWindowDecorVisibleFn,
}

impl OhosPcWindowHooks for CapiPcWindowHooksBridge {
    fn create_window(&self, config: &OhosCreateWindowConfig) -> Result<u64, FormaError> {
        let parent_id = config.parent_id.map_or(-1i64, i64::from);
        let display_id = config.display_id.map_or(-1i64, i64::from);
        let (title_ptr, title_len) = match config.title.as_deref() {
            Some(title) if !title.is_empty() => (title.as_ptr(), title.len()),
            _ => (ptr::null(), 0),
        };
        // SAFETY: Callback was validated non-null during registration and all slices remain live
        // for this synchronous C call; `create_window` must not retain borrowed pointers.
        let rc = unsafe {
            (self.create_window)(
                config.name.as_ptr(),
                config.name.len(),
                config.window_type as i32,
                parent_id,
                display_id,
                u8::from(config.decor_enabled),
                title_ptr,
                title_len,
                config.width_px,
                config.height_px,
            )
        };
        if rc <= 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("PC native create_window hook failed rc={rc}"),
            });
        }
        Ok(rc as u64)
    }

    fn destroy_window(&self, window_id: u64, name: &str) -> Result<(), FormaError> {
        // SAFETY: Callback was validated non-null during registration and `name` stays live
        // for this synchronous C call.
        let rc = unsafe { (self.destroy_window)(window_id, name.as_ptr(), name.len()) };
        if rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("PC native destroy_window hook failed rc={rc}"),
            });
        }
        Ok(())
    }

    fn set_window_decor_visible(&self, window_id: i32, visible: bool) -> Result<(), FormaError> {
        // SAFETY: Callback was validated non-null during registration and accepts scalar args only.
        let rc = unsafe { (self.set_window_decor_visible)(window_id, u8::from(visible)) };
        if rc != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("PC native set_window_decor_visible hook failed rc={rc}"),
            });
        }
        Ok(())
    }
}

static NODE_CONTENT_HOOKS: Mutex<Option<FormaOhosNodeContentHooks>> = Mutex::new(None);

enum NodeContentGeomSlot {
    Mount,
    Sync,
}

const MAX_AVOID_AREA_JSON_LEN: usize = 4096;
const MAX_FOLD_CREASES_JSON_LEN: usize = 2048;
const MAX_TEXT_INPUT_LEN: usize = 4096;
const ALLOWED_ROUTES: &[&str] = &["/", "/home", "/detail"];

fn decode_bool_flag(raw: u8) -> Option<bool> {
    match raw {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn validate_read_slice<'a>(ptr: *const u8, len: usize, max_len: usize) -> Result<&'a [u8], i32> {
    if ptr.is_null() {
        return Err(ERR_NULL_PTR);
    }
    if len == 0 || len > max_len || len > isize::MAX as usize {
        return Err(ERR_INVALID_ARG);
    }
    // SAFETY: Caller guarantees `ptr` is valid for reads of `len` bytes, and we verified
    // non-null, `0 < len <= max_len`, and `len <= isize::MAX`.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
}

fn copy_to_out_buf(src: &[u8], out_buf: *mut u8, out_cap: usize) -> Result<i64, i32> {
    if out_buf.is_null() {
        return Err(ERR_NULL_PTR);
    }
    if out_cap > isize::MAX as usize {
        return Err(ERR_INVALID_ARG);
    }
    if src.len() > out_cap {
        return Err(ERR_BUFFER_TOO_SMALL);
    }
    let written = i64::try_from(src.len()).map_err(|_| ERR_OVERFLOW)?;
    if !src.is_empty() {
        // SAFETY: `out_buf` is non-null, caller guarantees it is writable for `out_cap` bytes,
        // `src.len() <= out_cap`, and `src` is a freshly owned buffer that cannot overlap `out_buf`.
        unsafe {
            ptr::copy_nonoverlapping(src.as_ptr(), out_buf, src.len());
        }
    }
    Ok(written)
}

/// Return the stable `forma-ohos-napi` C-ABI version for `dlopen`/`dlsym` handshake (`SPEC-V4-01-R2`).
#[unsafe(no_mangle)]
pub extern "C" fn forma_ohos_abi_version() -> u32 {
    FORMA_OHOS_ABI_VERSION
}

/// Validate that the caller expects [`FORMA_OHOS_ABI_VERSION`] (`0` on match, `-10` otherwise).
#[unsafe(no_mangle)]
pub extern "C" fn forma_ohos_abi_handshake(expected_version: u32) -> i32 {
    if expected_version == FORMA_OHOS_ABI_VERSION {
        0
    } else {
        FORMA_OHOS_ERR_ABI_MISMATCH
    }
}

/// Create a new FormaUI HarmonyOS session and return its positive session ID (`< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_create(
    width: u32,
    height: u32,
    surface_ptr: u64,
) -> i32 {
    match crate::create_session(width, height, surface_ptr) {
        Ok(id) => i32::try_from(id).unwrap_or(ERR_OVERFLOW),
        Err(_) => ERR_RUNTIME,
    }
}

/// Close a live FormaUI HarmonyOS session (`0` on success, `< 0` if missing or on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_close(session_id: u32) -> i32 {
    match crate::close_session(session_id) {
        Ok(true) => 0,
        Ok(false) | Err(_) => ERR_RUNTIME,
    }
}

/// Resize a live FormaUI HarmonyOS session (`0` on success, `< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_resize(
    session_id: u32,
    width: u32,
    height: u32,
) -> i32 {
    match crate::resize_session(session_id, width, height) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Queue a pointer event for a live session (`0` on success, `< 0` on error).
///
/// `kind`: `0 = down`, `1 = move`, `2 = up`, `3 = cancel`.
/// `button`: `0 = primary`, `1 = secondary`, `2 = middle`, `3 = back`, `4 = forward`.
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_pointer(
    session_id: u32,
    kind: u8,
    x: f32,
    y: f32,
    button: u8,
) -> i32 {
    match crate::dispatch_pointer(session_id, kind, x, y, button) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Advance a live session by one P0–P7 frame and return its frame counter (`< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_tick(session_id: u32) -> i64 {
    match crate::tick_session(session_id) {
        Ok(frame) => i64::try_from(frame).unwrap_or_else(|_| i64::from(ERR_OVERFLOW)),
        Err(_) => i64::from(ERR_RUNTIME),
    }
}

/// Toggle HarmonyOS mobile light/dark theme (`dark`: `0` = light, `1` = dark).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_set_dark_mode(session_id: u32, dark: u8) -> i32 {
    let Some(is_dark) = decode_bool_flag(dark) else {
        return ERR_INVALID_ARG;
    };
    match crate::set_dark_mode(session_id, is_dark) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Apply a UTF-8 `Window.AvoidArea` JSON object to a live session (`0` on success, `< 0` on error).
///
/// # Safety
/// `json_ptr` must point to at least `json_len` readable bytes for the duration of this call.
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_avoid_area(
    session_id: u32,
    json_ptr: *const u8,
    json_len: usize,
) -> i32 {
    let bytes = match validate_read_slice(json_ptr, json_len, MAX_AVOID_AREA_JSON_LEN) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let Ok(json_str) = std::str::from_utf8(bytes) else {
        return ERR_INVALID_UTF8;
    };
    match crate::on_avoid_area(session_id, json_str) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Forward an OHOS key event to a live session (`0` on success, `< 0` on error).
///
/// `pressed`: `0` = release, `1` = press.
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_key(
    session_id: u32,
    keycode: i32,
    modifiers: u32,
    pressed: u8,
) -> i32 {
    let Some(is_pressed) = decode_bool_flag(pressed) else {
        return ERR_INVALID_ARG;
    };
    let Ok(mods) = u8::try_from(modifiers) else {
        return ERR_INVALID_ARG;
    };
    match crate::dispatch_key(session_id, keycode, mods, is_pressed) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Forward a 4-phase IME composition event to the focused node in a live session.
///
/// `phase`: `0` = began, `1` = updated (empty allowed), `2` = ended (non-empty UTF-8 required),
/// `3` = cancelled. Returns `1` when handled, `0` when ignored (no focused text target), or
/// `< 0` on error.
///
/// # Safety
/// When `phase` is `1` (with `text_len > 0`) or `2`, `text_ptr` must point to at least
/// `text_len` readable bytes for the duration of this call.
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_composition(
    session_id: u32,
    phase: u8,
    text_ptr: *const u8,
    text_len: usize,
) -> i32 {
    let result = match phase {
        0 => crate::dispatch_composition_began(session_id),
        1 => {
            let preedit = if text_len == 0 {
                ""
            } else {
                let bytes = match validate_read_slice(text_ptr, text_len, MAX_TEXT_INPUT_LEN) {
                    Ok(slice) => slice,
                    Err(code) => return code,
                };
                match std::str::from_utf8(bytes) {
                    Ok(s) => s,
                    Err(_) => return ERR_INVALID_UTF8,
                }
            };
            crate::dispatch_composition_updated(session_id, preedit)
        }
        2 => {
            let bytes = match validate_read_slice(text_ptr, text_len, MAX_TEXT_INPUT_LEN) {
                Ok(slice) => slice,
                Err(code) => return code,
            };
            let Ok(committed) = std::str::from_utf8(bytes) else {
                return ERR_INVALID_UTF8;
            };
            crate::dispatch_composition_ended(session_id, committed)
        }
        3 => crate::dispatch_composition_cancelled(session_id),
        _ => return ERR_INVALID_ARG,
    };
    match result {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Update foldable display posture and optional hinge rect in logical coordinates.
///
/// `is_foldable`: `0` or `1`; `state`: `0=Unknown`, `1=Flat`, `2=HalfOpened`, `3=Closed`.
/// Zero-area rectangles (`width == 0.0 || height == 0.0`) normalize to `hinge_rect: None`.
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_fold_posture(
    session_id: u32,
    is_foldable: u8,
    state: u8,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> i32 {
    let Some(foldable) = decode_bool_flag(is_foldable) else {
        return ERR_INVALID_ARG;
    };
    let fold_state = match state {
        0 => forma_kernel::FoldState::Unknown,
        1 => forma_kernel::FoldState::Flat,
        2 => forma_kernel::FoldState::HalfOpened,
        3 => forma_kernel::FoldState::Closed,
        _ => return ERR_INVALID_ARG,
    };
    let finite = x.is_finite() && y.is_finite() && width.is_finite() && height.is_finite();
    if !finite || width < 0.0 || height < 0.0 {
        return ERR_INVALID_ARG;
    }
    let hinge_rect = if width == 0.0 || height == 0.0 {
        None
    } else {
        Some(forma_kernel::Rect {
            x,
            y,
            width,
            height,
        })
    };
    let posture = forma_kernel::FoldPosture {
        is_foldable: foldable,
        state: fold_state,
        hinge_rect,
    };
    match crate::on_fold_posture(session_id, posture) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Update multi-crease foldable posture from a UTF-8 JSON array of crease rectangles.
///
/// `is_foldable`: `0` or `1`; `state`: `0=Unknown`, `1=Flat`, `2=HalfOpened`, `3=Closed`.
/// Allows `(null, 0)` as empty `"[]"`. Returns `0` on success or `< 0` on error.
///
/// # Safety
/// When `json_len > 0`, `json_ptr` must point to at least `json_len` readable bytes.
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_fold_creases(
    session_id: u32,
    is_foldable: u8,
    state: u8,
    json_ptr: *const u8,
    json_len: usize,
) -> i32 {
    let Some(foldable) = decode_bool_flag(is_foldable) else {
        return ERR_INVALID_ARG;
    };
    let fold_state = match state {
        0 => forma_kernel::FoldState::Unknown,
        1 => forma_kernel::FoldState::Flat,
        2 => forma_kernel::FoldState::HalfOpened,
        3 => forma_kernel::FoldState::Closed,
        _ => return ERR_INVALID_ARG,
    };
    let json_str = if json_len == 0 {
        "[]"
    } else {
        let bytes = match validate_read_slice(json_ptr, json_len, MAX_FOLD_CREASES_JSON_LEN) {
            Ok(slice) => slice,
            Err(code) => return code,
        };
        match std::str::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => return ERR_INVALID_UTF8,
        }
    };
    if forma_platform::harmonyos::parse_fold_creases_json(json_str).is_err() {
        return ERR_INVALID_ARG;
    }
    match crate::on_fold_creases(session_id, foldable, fold_state, json_str) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Update dynamic display scale factor (`densityPixels`) on a live session.
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_set_scale_factor(
    session_id: u32,
    scale_factor: f32,
) -> i32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return ERR_INVALID_ARG;
    }
    match crate::set_scale_factor(session_id, scale_factor) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Forward predictive back / navigate-back to a live session (`1` if consumed, `0` if unhandled, `< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_back_press(session_id: u32) -> i32 {
    match crate::on_back_press(session_id) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Forward committed UTF-8 text input to the focused node in a live session.
/// Returns `1` when handled, `0` when ignored (no focused text target), or `< 0` on error.
///
/// # Safety
/// `text_ptr` must point to at least `text_len` readable bytes for the duration of this call.
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_text_input(
    session_id: u32,
    text_ptr: *const u8,
    text_len: usize,
) -> i32 {
    let bytes = match validate_read_slice(text_ptr, text_len, MAX_TEXT_INPUT_LEN) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return ERR_INVALID_UTF8;
    };
    match crate::dispatch_text_input(session_id, text) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Mount (or re-mount) the styled FormaUI `FUIC v2` demo scene on a live session.
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_mount_demo(session_id: u32, dark: u8) -> i32 {
    let Some(is_dark) = decode_bool_flag(dark) else {
        return ERR_INVALID_ARG;
    };
    match crate::mount_demo(session_id, is_dark) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Render a session via `CpuBackend` and copy straight RGBA8 bytes into `out_buf`.
///
/// Returns bytes written on success or a negative error code (`ERR_BUFFER_TOO_SMALL` when
/// `out_cap < width * height * 4`). Neither `out_buf`, `out_w`, nor `out_h` are modified on error.
///
/// # Safety
/// `out_buf` must be writable for `out_cap` bytes; `out_w` and `out_h` must be aligned,
/// writable pointers to distinct `u32` slots that do not overlap `out_buf`.
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_render_rgba(
    session_id: u32,
    out_buf: *mut u8,
    out_cap: usize,
    out_w: *mut u32,
    out_h: *mut u32,
) -> i64 {
    if out_buf.is_null() || out_w.is_null() || out_h.is_null() {
        return i64::from(ERR_NULL_PTR);
    }
    if out_cap > isize::MAX as usize {
        return i64::from(ERR_INVALID_ARG);
    }
    let pixels = match crate::render_session_rgba(session_id) {
        Ok(buf) => buf,
        Err(_) => return i64::from(ERR_RUNTIME),
    };
    let written = match copy_to_out_buf(&pixels.rgba, out_buf, out_cap) {
        Ok(n) => n,
        Err(code) => return i64::from(code),
    };
    // SAFETY: `out_w` and `out_h` were checked non-null and caller guarantees aligned,
    // valid, non-overlapping writable pointers.
    unsafe {
        ptr::write(out_w, pixels.width);
        ptr::write(out_h, pixels.height);
    }
    written
}

/// Export the session's `FHMC` continuity envelope (allowlisted routes `["/", "/home", "/detail"]`).
///
/// Returns bytes written on success or a negative error code.
///
/// # Safety
/// `out_buf` must be writable for `out_cap` bytes.
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_export_fhmc(
    session_id: u32,
    out_buf: *mut u8,
    out_cap: usize,
) -> i64 {
    if out_buf.is_null() {
        return i64::from(ERR_NULL_PTR);
    }
    if out_cap > isize::MAX as usize {
        return i64::from(ERR_INVALID_ARG);
    }
    let packet = match crate::export_continuity_fhmc(session_id, ALLOWED_ROUTES) {
        Ok(bytes) => bytes,
        Err(_) => return i64::from(ERR_RUNTIME),
    };
    match copy_to_out_buf(&packet, out_buf, out_cap) {
        Ok(n) => n,
        Err(code) => i64::from(code),
    }
}

/// Validate and restore an `FHMC` continuity envelope (`0` on success, `< 0` on error).
///
/// # Safety
/// `data_ptr` must point to at least `data_len` readable bytes for the duration of this call.
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_restore_fhmc(
    session_id: u32,
    data_ptr: *const u8,
    data_len: usize,
) -> i32 {
    let bytes = match validate_read_slice(data_ptr, data_len, MAX_CONTINUITY_BYTES) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    match crate::restore_continuity_fhmc(session_id, bytes, ALLOWED_ROUTES) {
        Ok(_) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Return the live accessibility node count for a session (`< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_ax_count(session_id: u32) -> i64 {
    match crate::accessibility_node_count(session_id) {
        Ok(count) => i64::try_from(count).unwrap_or_else(|_| i64::from(ERR_OVERFLOW)),
        Err(_) => i64::from(ERR_RUNTIME),
    }
}

/// Apply form factor, dark mode, contrast mode, and reduced-motion appearance atomically.
///
/// # Safety
/// `appearance` must be null or point to a valid, aligned [`FormaOhosAppearance`] for the
/// duration of this call. Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_set_appearance(
    session_id: u32,
    appearance: *const FormaOhosAppearance,
) -> i32 {
    if appearance.is_null() {
        return ERR_NULL_PTR;
    }
    if !appearance.is_aligned() {
        return ERR_INVALID_ARG;
    }
    // SAFETY: `appearance` was checked non-null and aligned, and caller guarantees it points
    // to an initialized `FormaOhosAppearance` with plain `u32` fields.
    let raw = unsafe { ptr::read(appearance) };
    let form_factor = match raw.form_factor {
        0 => HarmonyFormFactor::Mobile,
        1 => HarmonyFormFactor::Pc2In1,
        _ => return ERR_INVALID_ARG,
    };
    let scheme = match raw.dark {
        0 => ColorScheme::Light,
        1 => ColorScheme::Dark,
        _ => return ERR_INVALID_ARG,
    };
    let contrast = match raw.contrast_mode {
        0 => ContrastMode::Standard,
        1 => ContrastMode::High,
        2 => ContrastMode::ForcedColors,
        _ => return ERR_INVALID_ARG,
    };
    let reduced_motion = match raw.reduced_motion {
        0 => false,
        1 => true,
        _ => return ERR_INVALID_ARG,
    };
    let next = ThemeAppearance {
        scheme,
        contrast,
        reduced_motion,
    };
    match crate::set_appearance(session_id, form_factor, next) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Serialize the ABI v3 accessibility snapshot JSON into `out_ptr[..out_len]`.
///
/// Pass `(null, 0)` to query the required byte length without writing. Returns `< 0` on error
/// (`-1` null with non-zero length, `-2` length > `isize::MAX`, `-3` short buffer with zero writes,
/// `-4` unknown session, `-5` payload > `i32::MAX`).
///
/// # Safety
/// When `out_ptr` is non-null, it must be writable for `out_len` bytes for this call.
/// Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_get_ax_snapshot_v3(
    session_id: u32,
    out_ptr: *mut u8,
    out_len: usize,
) -> i32 {
    if out_ptr.is_null() && out_len > 0 {
        return ERR_NULL_PTR;
    }
    if out_len > isize::MAX as usize {
        return ERR_INVALID_ARG;
    }
    let json = match crate::accessibility_snapshot_v3(session_id) {
        Ok(s) => s,
        Err(_) => return ERR_RUNTIME,
    };
    // Check i32 overflow before copying so zero bytes are written on error.
    let req = match i32::try_from(json.len()) {
        Ok(n) => n,
        Err(_) => return ERR_OVERFLOW,
    };
    if out_ptr.is_null() {
        return req;
    }
    match copy_to_out_buf(json.as_bytes(), out_ptr, out_len) {
        Ok(_) => req,
        Err(code) => code,
    }
}

/// Dispatch an ABI v3 IME commit or composing update using UTF-8 byte offsets.
///
/// Allows `(null, 0)` as empty string `""` (e.g. clearing composing state). Returns `1` when
/// handled, `0` when ignored, or `< 0` on error.
///
/// # Safety
/// When `utf8_len > 0`, `utf8_ptr` must point to at least `utf8_len` readable bytes for this call.
/// Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_ime_commit_v3(
    session_id: u32,
    utf8_ptr: *const u8,
    utf8_len: usize,
    cursor: i32,
    composing_start: i32,
    composing_end: i32,
) -> i32 {
    let text = if utf8_len == 0 {
        ""
    } else {
        let bytes = match validate_read_slice(utf8_ptr, utf8_len, MAX_TEXT_INPUT_LEN) {
            Ok(slice) => slice,
            Err(code) => return code,
        };
        match std::str::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => return ERR_INVALID_UTF8,
        }
    };
    if validate_ime_commit_v3(text, cursor, composing_start, composing_end).is_err() {
        return ERR_INVALID_ARG;
    }
    match crate::dispatch_ime_commit_v3(session_id, text, cursor, composing_start, composing_end) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Register (or clear when `hooks` is null) the global `ArkUI_NodeContent` host hook table.
///
/// Partial-null hook tables return `-1` without overwriting previously registered hooks;
/// unaligned pointers return `-2`.
///
/// # Safety
/// When `hooks` is non-null, it must point to a valid, aligned [`FormaOhosNodeContentHooks`]
/// whose non-null function pointers remain valid until replaced or cleared.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_node_content_register(
    hooks: *const FormaOhosNodeContentHooks,
) -> i32 {
    if hooks.is_null() {
        let mut guard = NODE_CONTENT_HOOKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = None;
        return 0;
    }
    if !hooks.is_aligned() {
        return ERR_INVALID_ARG;
    }
    // SAFETY: `hooks` was checked non-null and aligned, and caller guarantees it points to
    // an initialized `FormaOhosNodeContentHooks`.
    let table = unsafe { ptr::read(hooks) };
    if table.mount.is_none() || table.sync.is_none() || table.unmount.is_none() {
        return ERR_NULL_PTR;
    }
    let mut guard = NODE_CONTENT_HOOKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *guard = Some(table);
    0
}

/// Register (or clear when `hooks` is null) the process-level HarmonyOS PC multi-window hook table.
///
/// Partial-null hook tables return `-1` without overwriting previously registered hooks;
/// unaligned pointers return `-2`.
///
/// # Safety
/// When `hooks` is non-null, it must point to a valid, aligned [`FormaOhosPcWindowHooks`]
/// whose non-null function pointers remain valid until replaced or cleared.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_pc_window_hooks_register(
    hooks: *const FormaOhosPcWindowHooks,
) -> i32 {
    if hooks.is_null() {
        clear_pc_window_hooks();
        return 0;
    }
    if !hooks.is_aligned() {
        return ERR_INVALID_ARG;
    }
    // SAFETY: `hooks` was checked non-null and aligned, and caller guarantees it points to
    // an initialized `FormaOhosPcWindowHooks`.
    let table = unsafe { ptr::read(hooks) };
    let (Some(create_window), Some(destroy_window), Some(set_window_decor_visible)) = (
        table.create_window,
        table.destroy_window,
        table.set_window_decor_visible,
    ) else {
        return ERR_NULL_PTR;
    };
    register_pc_window_hooks(Arc::new(CapiPcWindowHooksBridge {
        create_window,
        destroy_window,
        set_window_decor_visible,
    }));
    0
}

#[allow(clippy::too_many_arguments)]
fn dispatch_node_content_geom(
    slot: NodeContentGeomSlot,
    content_handle: u64,
    window_id: u64,
    view_id: u64,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    clip_radius: f32,
    z_order: i32,
    hidden: u8,
) -> i32 {
    if content_handle == 0 {
        return ERR_NULL_PTR;
    }
    if view_id == 0
        || !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || !clip_radius.is_finite()
        || width < 0.0
        || height < 0.0
        || clip_radius < 0.0
        || hidden > 1
    {
        return ERR_INVALID_ARG;
    }
    let hook_fn = {
        let guard = NODE_CONTENT_HOOKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(hooks) = *guard else {
            return ERR_RUNTIME;
        };
        let slot_fn = match slot {
            NodeContentGeomSlot::Mount => hooks.mount,
            NodeContentGeomSlot::Sync => hooks.sync,
        };
        let Some(f) = slot_fn else {
            return ERR_RUNTIME;
        };
        f
    };
    // SAFETY: Caller registered a valid C callback for this slot, and `NODE_CONTENT_HOOKS` is
    // released above so re-entrant hook calls cannot deadlock.
    unsafe {
        hook_fn(
            content_handle,
            window_id,
            view_id,
            x,
            y,
            width,
            height,
            clip_radius,
            z_order,
            hidden,
        )
    }
}

/// Forward a native `ArkUI_NodeContent` mount request to the registered host hook.
///
/// # Safety
/// The registered mount callback must uphold the ABI contract specified in
/// [`FormaOhosNodeContentMountFn`] and safely accept the provided `content_handle`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn forma_ohos_node_content_mount(
    content_handle: u64,
    window_id: u64,
    view_id: u64,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    clip_radius: f32,
    z_order: i32,
    hidden: u8,
) -> i32 {
    dispatch_node_content_geom(
        NodeContentGeomSlot::Mount,
        content_handle,
        window_id,
        view_id,
        x,
        y,
        width,
        height,
        clip_radius,
        z_order,
        hidden,
    )
}

/// Forward a native `ArkUI_NodeContent` geometry sync request to the registered host hook.
///
/// # Safety
/// The registered sync callback must uphold the ABI contract specified in
/// [`FormaOhosNodeContentSyncFn`] and safely accept the provided `content_handle`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn forma_ohos_node_content_sync(
    content_handle: u64,
    window_id: u64,
    view_id: u64,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    clip_radius: f32,
    z_order: i32,
    hidden: u8,
) -> i32 {
    dispatch_node_content_geom(
        NodeContentGeomSlot::Sync,
        content_handle,
        window_id,
        view_id,
        x,
        y,
        width,
        height,
        clip_radius,
        z_order,
        hidden,
    )
}

/// Forward an OHOS axis/scroll delta event to a live session (`0` on success, `< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_axis(
    session_id: u32,
    delta_x: f32,
    delta_y: f32,
) -> i32 {
    if !delta_x.is_finite() || !delta_y.is_finite() {
        return ERR_INVALID_ARG;
    }
    match crate::dispatch_axis(session_id, delta_x, delta_y) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Forward an OHOS pointer hover state event to a live session (`0` on success, `< 0` on error).
///
/// `is_hover`: `0` = exit hover, `1` = enter/active hover.
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_on_hover(
    session_id: u32,
    is_hover: u8,
    x: f32,
    y: f32,
) -> i32 {
    let Some(hovering) = decode_bool_flag(is_hover) else {
        return ERR_INVALID_ARG;
    };
    if !x.is_finite() || !y.is_finite() {
        return ERR_INVALID_ARG;
    }
    match crate::dispatch_hover(session_id, hovering, x, y) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Forward a batch of OHOS multi-touch points preserving `pointer_id` and `pressure`.
///
/// # Safety
/// `points_ptr` must be valid for reads of `count` initialized [`FormaOhosTouchPoint`] entries
/// for the duration of this call. Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_pointer_batch(
    session_id: u32,
    points_ptr: *const FormaOhosTouchPoint,
    count: usize,
) -> i32 {
    if points_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if !points_ptr.is_aligned() {
        return ERR_INVALID_ARG;
    }
    if count == 0 || count > MAX_TOUCH_POINTS {
        return ERR_INVALID_ARG;
    }
    let Some(byte_len) = count.checked_mul(core::mem::size_of::<FormaOhosTouchPoint>()) else {
        return ERR_OVERFLOW;
    };
    if byte_len > isize::MAX as usize {
        return ERR_OVERFLOW;
    }
    // SAFETY: `points_ptr` was checked non-null and aligned, `0 < count <= MAX_TOUCH_POINTS`,
    // `count * size_of::<FormaOhosTouchPoint>() <= isize::MAX`, and caller guarantees readability.
    let raw = unsafe { slice::from_raw_parts(points_ptr, count) };
    let mut converted = Vec::with_capacity(raw.len());
    for pt in raw {
        if !pt.x.is_finite() || !pt.y.is_finite() || !pt.pressure.is_finite() || pt.kind > 3 {
            return ERR_INVALID_ARG;
        }
        converted.push(OhosTouchPoint {
            pointer_id: pt.pointer_id,
            x: pt.x,
            y: pt.y,
            pressure: pt.pressure.clamp(0.0, 1.0),
            kind: pt.kind,
        });
    }
    match crate::dispatch_pointer_batch(session_id, &converted) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Validate and store an RGBA8 image buffer in the session clipboard slot (`0` on success, `< 0` on error).
///
/// Enforces non-zero dimensions `<= MAX_CLIPBOARD_IMAGE_DIM`, checked `width * height * 4 <= MAX_CLIPBOARD_BYTES`,
/// and exact `rgba_len == width * height * 4`.
///
/// # Safety
/// `rgba_ptr` must point to at least `rgba_len` readable bytes for the duration of this call.
/// Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_clipboard_set_image_rgba(
    session_id: u32,
    width: u32,
    height: u32,
    rgba_ptr: *const u8,
    rgba_len: usize,
) -> i32 {
    if rgba_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if width == 0 || height == 0 {
        return ERR_INVALID_ARG;
    }
    let Some(expected) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return ERR_OVERFLOW;
    };
    if expected > MAX_CLIPBOARD_BYTES {
        return ERR_OVERFLOW;
    }
    if width > MAX_CLIPBOARD_IMAGE_DIM || height > MAX_CLIPBOARD_IMAGE_DIM {
        return ERR_INVALID_ARG;
    }
    if rgba_len != expected || rgba_len > isize::MAX as usize {
        return ERR_INVALID_ARG;
    }
    // SAFETY: `rgba_ptr` is non-null, `rgba_len == expected <= MAX_CLIPBOARD_BYTES <= isize::MAX`,
    // and caller guarantees `rgba_len` readable bytes.
    let bytes = unsafe { slice::from_raw_parts(rgba_ptr, rgba_len) };
    match crate::clipboard_set_image_rgba(session_id, width, height, bytes) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Read the session clipboard RGBA8 image into `out_buf`, writing `(width, height)` on success.
///
/// Pass `(null, 0)` for `out_buf`/`out_cap` to query required byte length without copying.
/// Returns `0` when no image is stored (`out_w = 0, out_h = 0`), or negative error codes
/// without mutating output buffers on error.
///
/// # Safety
/// `out_w` and `out_h` must be aligned, non-overlapping writable pointers to `u32`.
/// When `out_buf` is non-null, it must be writable for `out_cap` bytes.
/// Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_clipboard_get_image_rgba(
    session_id: u32,
    out_buf: *mut u8,
    out_cap: usize,
    out_w: *mut u32,
    out_h: *mut u32,
) -> i64 {
    if out_w.is_null() || out_h.is_null() || (out_buf.is_null() && out_cap > 0) {
        return i64::from(ERR_NULL_PTR);
    }
    if !out_w.is_aligned() || !out_h.is_aligned() {
        return i64::from(ERR_INVALID_ARG);
    }
    if out_cap > isize::MAX as usize {
        return i64::from(ERR_INVALID_ARG);
    }
    let maybe_img = match crate::clipboard_get_image_rgba(session_id) {
        Ok(img) => img,
        Err(_) => return i64::from(ERR_RUNTIME),
    };
    let Some(img) = maybe_img else {
        // SAFETY: `out_w` and `out_h` were verified non-null and caller guarantees valid writable pointers.
        unsafe {
            ptr::write(out_w, 0);
            ptr::write(out_h, 0);
        }
        return 0;
    };
    let req = match i64::try_from(img.rgba.len()) {
        Ok(n) => n,
        Err(_) => return i64::from(ERR_OVERFLOW),
    };
    if out_buf.is_null() {
        // SAFETY: `out_w` and `out_h` were verified non-null and caller guarantees valid writable pointers.
        unsafe {
            ptr::write(out_w, img.width);
            ptr::write(out_h, img.height);
        }
        return req;
    }
    let written = match copy_to_out_buf(&img.rgba, out_buf, out_cap) {
        Ok(n) => n,
        Err(code) => return i64::from(code),
    };
    // SAFETY: `out_w` and `out_h` were verified non-null and caller guarantees distinct writable pointers.
    unsafe {
        ptr::write(out_w, img.width);
        ptr::write(out_h, img.height);
    }
    written
}

/// Validate a UDMF drop payload honestly without claiming `UDMF_DRAG_DROP` on `Pc2In1`.
///
/// Null pointers with `len == 0` are treated as absent. Returns `0` when valid, `-1` for null
/// pointer with non-zero length, `-2` for invalid/oversized/non-finite/NUL payload, or `-7` for
/// invalid UTF-8.
///
/// # Safety
/// When `text_len > 0`, `text_ptr` must point to at least `text_len` readable bytes.
/// When `uri_len > 0`, `uri_ptr` must point to at least `uri_len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_udmf_validate_payload(
    text_ptr: *const u8,
    text_len: usize,
    uri_ptr: *const u8,
    uri_len: usize,
    x: f32,
    y: f32,
) -> i32 {
    if !x.is_finite() || !y.is_finite() {
        return ERR_INVALID_ARG;
    }
    let text = if text_len == 0 {
        None
    } else {
        let bytes = match validate_read_slice(text_ptr, text_len, MAX_TEXT_INPUT_LEN) {
            Ok(slice) => slice,
            Err(code) => return code,
        };
        let Ok(s) = std::str::from_utf8(bytes) else {
            return ERR_INVALID_UTF8;
        };
        Some(s.to_owned())
    };
    let uri = if uri_len == 0 {
        None
    } else {
        let bytes = match validate_read_slice(uri_ptr, uri_len, MAX_CLIPBOARD_URI_BYTES) {
            Ok(slice) => slice,
            Err(code) => return code,
        };
        let Ok(s) = std::str::from_utf8(bytes) else {
            return ERR_INVALID_UTF8;
        };
        Some(s.to_owned())
    };
    match crate::udmf_validate_payload(text, uri, x, y) {
        Ok(()) => 0,
        Err(_) => ERR_INVALID_ARG,
    }
}

/// Forward a native `ArkUI_NodeContent` unmount request to the registered host hook.
///
/// # Safety
/// The registered unmount callback must uphold the ABI contract specified in
/// [`FormaOhosNodeContentUnmountFn`] and safely accept the provided `content_handle`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_node_content_unmount(
    content_handle: u64,
    window_id: u64,
    view_id: u64,
) -> i32 {
    if content_handle == 0 {
        return ERR_NULL_PTR;
    }
    if view_id == 0 {
        return ERR_INVALID_ARG;
    }
    let unmount_fn = {
        let guard = NODE_CONTENT_HOOKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(hooks) = *guard else {
            return ERR_RUNTIME;
        };
        let Some(f) = hooks.unmount else {
            return ERR_RUNTIME;
        };
        f
    };
    // SAFETY: Caller registered a valid C callback for this slot, and `NODE_CONTENT_HOOKS` is
    // released above so re-entrant hook calls cannot deadlock.
    unsafe { unmount_fn(content_handle, window_id, view_id) }
}

/// Statelessly validate a BCP-47 locale tag without requiring a session or thread-local host.
///
/// Returns `0` when valid, `-1` for null pointer, `-2` for empty/oversized/malformed tag, or
/// `-7` for invalid UTF-8.
///
/// # Safety
/// `utf8_ptr` must point to at least `utf8_len` readable bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_validate_locale(utf8_ptr: *const u8, utf8_len: usize) -> i32 {
    let bytes = match validate_read_slice(utf8_ptr, utf8_len, MAX_LOCALE_TAG_LEN) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return ERR_INVALID_UTF8;
    };
    if validate_bcp47_locale(raw).is_err() {
        return ERR_INVALID_ARG;
    }
    0
}

/// Set the session's active BCP-47 system locale (`0` on success, `< 0` on error).
///
/// Error codes: `-1` null pointer, `-2` empty/oversized/malformed BCP-47 tag,
/// `-4` unknown session, `-7` invalid UTF-8.
///
/// # Safety
/// `locale_ptr` must point to at least `locale_len` readable bytes for this call.
/// Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_set_locale(
    session_id: u32,
    locale_ptr: *const u8,
    locale_len: usize,
) -> i32 {
    let bytes = match validate_read_slice(locale_ptr, locale_len, MAX_LOCALE_TAG_LEN) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return ERR_INVALID_UTF8;
    };
    let Ok(normalized) = validate_bcp47_locale(raw) else {
        return ERR_INVALID_ARG;
    };
    match crate::set_system_locale(session_id, &normalized) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

/// Read the focused text input's cursor rect into `out_rect` for IME candidate placement.
///
/// Returns `1` when written, `0` when no text input is focused (output unchanged), or `< 0` on error.
///
/// # Safety
/// `out_rect` must be null or point to an aligned, writable [`FormaOhosImeCursorRect`].
/// Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_get_ime_cursor_rect(
    session_id: u32,
    out_rect: *mut FormaOhosImeCursorRect,
) -> i32 {
    if out_rect.is_null() {
        return ERR_NULL_PTR;
    }
    if !out_rect.is_aligned() {
        return ERR_INVALID_ARG;
    }
    let maybe_rect = match crate::ime_cursor_rect(session_id) {
        Ok(r) => r,
        Err(_) => return ERR_RUNTIME,
    };
    let Some(rect) = maybe_rect else {
        return 0;
    };
    // SAFETY: `out_rect` was verified non-null and aligned, and caller guarantees it is writable.
    unsafe {
        ptr::write(
            out_rect,
            FormaOhosImeCursorRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
        );
    }
    1
}

/// Dispatch an `OH_ArkUI_AccessibilityProvider` semantic action on a live session node.
///
/// Returns `1` when handled, `0` when the node is absent/stale or unsupported, or `< 0` on error
/// (`-1` null with non-zero len, `-2` invalid arg/action, `-4` unknown session, `-7` invalid UTF-8).
///
/// # Safety
/// When `text_len > 0`, `text_ptr` must point to at least `text_len` readable bytes for this call.
/// Must be called on the UI thread owning [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_ax_perform_action(
    session_id: u32,
    element_id: u64,
    action_code: u32,
    text_ptr: *const u8,
    text_len: usize,
) -> i32 {
    let text_arg = if text_len == 0 {
        if text_ptr.is_null() {
            None
        } else {
            Some(String::new())
        }
    } else {
        let bytes = match validate_read_slice(text_ptr, text_len, MAX_TEXT_INPUT_LEN) {
            Ok(slice) => slice,
            Err(code) => return code,
        };
        let Ok(s) = std::str::from_utf8(bytes) else {
            return ERR_INVALID_UTF8;
        };
        Some(s.to_owned())
    };
    if map_ohos_a11y_action(element_id, action_code, text_arg.clone()).is_err() {
        return ERR_INVALID_ARG;
    }
    match crate::dispatch_ax_action(session_id, element_id, action_code, text_arg) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => ERR_RUNTIME,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn is_non_uniform_rgba(buf: &[u8]) -> bool {
        let Some((first, rest)) = buf.as_chunks::<4>().0.split_first() else {
            return false;
        };
        rest.iter().any(|px| px != first)
    }

    #[test]
    fn capi_full_session_lifecycle_renders_theme_changes_and_guards_errors() {
        const W: u32 = 320;
        const H: u32 = 240;
        let expected_bytes = (W as usize) * (H as usize) * 4;

        // SAFETY: All pointers in this test reference valid local stack/heap storage.
        unsafe {
            let sid_raw = forma_ohos_session_create(W, H, 0xCAFE);
            assert!(sid_raw > 0, "expected positive session id, got {sid_raw}");
            let sid = u32::try_from(sid_raw).unwrap();

            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);
            assert_eq!(forma_ohos_session_mount_demo(sid, 2), ERR_INVALID_ARG);

            // Re-mounting twice stays idempotent and leak-free.
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            let mut light_rgba = vec![0u8; expected_bytes];
            let mut out_w = 0u32;
            let mut out_h = 0u32;
            let light_n = forma_ohos_session_render_rgba(
                sid,
                light_rgba.as_mut_ptr(),
                light_rgba.len(),
                &mut out_w,
                &mut out_h,
            );
            assert_eq!(light_n, i64::try_from(expected_bytes).unwrap());
            assert_eq!((out_w, out_h), (W, H));
            assert!(
                is_non_uniform_rgba(&light_rgba),
                "expected non-uniform light theme RGBA frame"
            );

            // Small buffer returns ERR_BUFFER_TOO_SMALL without mutating dimensions.
            let mut tiny = [0u8; 8];
            let mut sentinel_w = 99u32;
            let mut sentinel_h = 99u32;
            assert_eq!(
                forma_ohos_session_render_rgba(
                    sid,
                    tiny.as_mut_ptr(),
                    tiny.len(),
                    &mut sentinel_w,
                    &mut sentinel_h
                ),
                i64::from(ERR_BUFFER_TOO_SMALL)
            );
            assert_eq!((sentinel_w, sentinel_h), (99, 99));

            // Null pointer guards on every pointer-accepting entrypoint.
            assert_eq!(
                forma_ohos_session_render_rgba(
                    sid,
                    ptr::null_mut(),
                    expected_bytes,
                    &mut out_w,
                    &mut out_h
                ),
                i64::from(ERR_NULL_PTR)
            );
            assert_eq!(
                forma_ohos_session_render_rgba(
                    sid,
                    light_rgba.as_mut_ptr(),
                    expected_bytes,
                    ptr::null_mut(),
                    &mut out_h
                ),
                i64::from(ERR_NULL_PTR)
            );
            assert_eq!(
                forma_ohos_session_render_rgba(
                    sid,
                    light_rgba.as_mut_ptr(),
                    expected_bytes,
                    &mut out_w,
                    ptr::null_mut()
                ),
                i64::from(ERR_NULL_PTR)
            );
            assert_eq!(
                forma_ohos_session_on_avoid_area(sid, ptr::null(), 10),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_export_fhmc(sid, ptr::null_mut(), 64),
                i64::from(ERR_NULL_PTR)
            );
            assert_eq!(
                forma_ohos_session_restore_fhmc(sid, ptr::null(), 32),
                ERR_NULL_PTR
            );

            // AvoidArea UTF-8 and valid JSON update.
            let bad_utf8 = [0xFFu8, 0xFEu8];
            assert_eq!(
                forma_ohos_session_on_avoid_area(sid, bad_utf8.as_ptr(), bad_utf8.len()),
                ERR_INVALID_UTF8
            );
            let avoid_json = br#"{"type":"system","top":32,"right":0,"bottom":16,"left":0}"#;
            assert_eq!(
                forma_ohos_session_on_avoid_area(sid, avoid_json.as_ptr(), avoid_json.len()),
                0
            );

            // Pointer + tick roundtrip.
            assert_eq!(forma_ohos_session_pointer(sid, 0, 160.0, 180.0, 0), 0);
            assert_eq!(forma_ohos_session_pointer(sid, 2, 160.0, 180.0, 0), 0);
            assert!(forma_ohos_session_tick(sid) >= 1);

            // Dark mode toggle changes rendered RGBA pixels.
            assert_eq!(forma_ohos_session_set_dark_mode(sid, 1), 0);
            assert_eq!(forma_ohos_session_set_dark_mode(sid, 7), ERR_INVALID_ARG);
            let mut dark_rgba = vec![0u8; expected_bytes];
            let dark_n = forma_ohos_session_render_rgba(
                sid,
                dark_rgba.as_mut_ptr(),
                dark_rgba.len(),
                &mut out_w,
                &mut out_h,
            );
            assert_eq!(dark_n, i64::try_from(expected_bytes).unwrap());
            assert!(is_non_uniform_rgba(&dark_rgba));
            assert_ne!(
                light_rgba, dark_rgba,
                "expected light and dark theme renders to differ"
            );

            // Resize keeps demo mounted and updates rendered output dimensions.
            assert_eq!(forma_ohos_session_resize(sid, 240, 180), 0);
            let mut resized_rgba = vec![0u8; 240 * 180 * 4];
            let resized_n = forma_ohos_session_render_rgba(
                sid,
                resized_rgba.as_mut_ptr(),
                resized_rgba.len(),
                &mut out_w,
                &mut out_h,
            );
            assert_eq!(resized_n, 240 * 180 * 4);
            assert_eq!((out_w, out_h), (240, 180));
            assert!(is_non_uniform_rgba(&resized_rgba));

            // FHMC export/restore roundtrip + small buffer + invalid payload.
            let mut fhmc_tiny = [0u8; 4];
            assert_eq!(
                forma_ohos_session_export_fhmc(sid, fhmc_tiny.as_mut_ptr(), fhmc_tiny.len()),
                i64::from(ERR_BUFFER_TOO_SMALL)
            );
            let mut fhmc_buf = vec![0u8; 256];
            let fhmc_len =
                forma_ohos_session_export_fhmc(sid, fhmc_buf.as_mut_ptr(), fhmc_buf.len());
            assert!(
                fhmc_len > 0,
                "expected positive FHMC length, got {fhmc_len}"
            );
            let fhmc_saved = fhmc_buf[..usize::try_from(fhmc_len).unwrap()].to_vec();
            assert_eq!(
                forma_ohos_session_restore_fhmc(sid, fhmc_saved.as_ptr(), fhmc_saved.len()),
                0
            );
            assert_eq!(
                forma_ohos_session_restore_fhmc(sid, b"BAD!".as_ptr(), 4),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_restore_fhmc(sid, fhmc_saved.as_ptr(), 0),
                ERR_INVALID_ARG
            );

            // Accessibility nodes must be populated (Heading, Text, TextInput, Button).
            let ax_count = forma_ohos_session_ax_count(sid);
            assert_eq!(ax_count, 4, "expected ax_count == 4, got {ax_count}");

            // Close and verify subsequent calls return negative error codes.
            assert_eq!(forma_ohos_session_close(sid), 0);
            assert_eq!(forma_ohos_session_close(sid), ERR_RUNTIME);
            assert_eq!(forma_ohos_session_tick(sid), i64::from(ERR_RUNTIME));
            assert_eq!(forma_ohos_session_ax_count(sid), i64::from(ERR_RUNTIME));
            assert_eq!(forma_ohos_session_resize(sid, 100, 100), ERR_RUNTIME);
            assert_eq!(forma_ohos_session_pointer(sid, 0, 1.0, 1.0, 0), ERR_RUNTIME);
            assert_eq!(forma_ohos_session_set_dark_mode(sid, 0), ERR_RUNTIME);
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), ERR_RUNTIME);
            assert_eq!(
                forma_ohos_session_render_rgba(
                    sid,
                    light_rgba.as_mut_ptr(),
                    light_rgba.len(),
                    &mut out_w,
                    &mut out_h
                ),
                i64::from(ERR_RUNTIME)
            );
            assert_eq!(
                forma_ohos_session_export_fhmc(sid, fhmc_buf.as_mut_ptr(), fhmc_buf.len()),
                i64::from(ERR_RUNTIME)
            );
            assert_eq!(
                forma_ohos_session_restore_fhmc(sid, fhmc_saved.as_ptr(), fhmc_saved.len()),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_on_avoid_area(sid, avoid_json.as_ptr(), avoid_json.len()),
                ERR_RUNTIME
            );
        }
    }

    #[test]
    fn capi_on_text_input_validates_inputs_and_dispatches_utf8_cjk() {
        const KEYCODE_TAB: i32 = 2049;
        let cjk = "Forma鸿蒙";
        let preedit = "ni";
        let committed = "你";
        let oversized = vec![b'a'; MAX_TEXT_INPUT_LEN + 1];
        let bad_utf8 = [0xFFu8, 0xFEu8];

        // SAFETY: All pointers in this test reference valid local stack/heap storage or null guards.
        unsafe {
            assert_eq!(
                forma_ohos_session_on_text_input(u32::MAX, cjk.as_ptr(), cjk.len()),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_on_key(u32::MAX, KEYCODE_TAB, 0, 1),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_on_composition(u32::MAX, 0, ptr::null(), 0),
                ERR_RUNTIME
            );

            let sid_raw = forma_ohos_session_create(320, 240, 0xBEEF);
            assert!(sid_raw > 0, "expected positive session id, got {sid_raw}");
            let sid = u32::try_from(sid_raw).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            assert_eq!(
                forma_ohos_session_on_text_input(sid, ptr::null(), 4),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_on_text_input(sid, ptr::null(), 0),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_on_text_input(sid, cjk.as_ptr(), 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_text_input(sid, bad_utf8.as_ptr(), bad_utf8.len()),
                ERR_INVALID_UTF8
            );
            assert_eq!(
                forma_ohos_session_on_text_input(sid, oversized.as_ptr(), oversized.len()),
                ERR_INVALID_ARG
            );
            // Before Tab focuses Quick Note, text input returns `0` (no focused text target).
            assert_eq!(
                forma_ohos_session_on_text_input(sid, cjk.as_ptr(), cjk.len()),
                0
            );

            // Key / composition argument validation.
            assert_eq!(
                forma_ohos_session_on_key(sid, KEYCODE_TAB, 0, 2),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_key(sid, KEYCODE_TAB, 256, 1),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 9, ptr::null(), 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 1, ptr::null(), 4),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 1, bad_utf8.as_ptr(), bad_utf8.len()),
                ERR_INVALID_UTF8
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 1, oversized.as_ptr(), oversized.len()),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 2, ptr::null(), 4),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 2, committed.as_ptr(), 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 2, bad_utf8.as_ptr(), bad_utf8.len()),
                ERR_INVALID_UTF8
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 2, oversized.as_ptr(), oversized.len()),
                ERR_INVALID_ARG
            );

            // First Tab press focuses Quick Note before cta_btn.
            assert_eq!(forma_ohos_session_on_key(sid, KEYCODE_TAB, 0, 1), 0);
            assert!(forma_ohos_session_tick(sid) >= 0);

            // 4-phase IME composition lifecycle succeeds once Quick Note holds focus.
            assert_eq!(forma_ohos_session_on_composition(sid, 0, ptr::null(), 0), 1);
            assert_eq!(forma_ohos_session_on_composition(sid, 1, ptr::null(), 0), 1);
            assert_eq!(
                forma_ohos_session_on_composition(sid, 1, preedit.as_ptr(), preedit.len()),
                1
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 2, committed.as_ptr(), committed.len()),
                1
            );
            assert_eq!(forma_ohos_session_on_composition(sid, 0, ptr::null(), 0), 1);
            assert_eq!(forma_ohos_session_on_composition(sid, 3, ptr::null(), 0), 1);

            // Direct UTF-8 CJK text input mutates the focused Quick Note node.
            assert_eq!(
                forma_ohos_session_on_text_input(sid, cjk.as_ptr(), cjk.len()),
                1
            );

            assert_eq!(forma_ohos_session_close(sid), 0);
            assert_eq!(
                forma_ohos_session_on_text_input(sid, cjk.as_ptr(), cjk.len()),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_on_key(sid, KEYCODE_TAB, 0, 1),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_on_composition(sid, 0, ptr::null(), 0),
                ERR_RUNTIME
            );
        }
    }

    #[test]
    fn capi_exports_abi_version_three_and_rejects_v2() {
        assert_eq!(forma_ohos_abi_version(), 3);
        assert_eq!(forma_ohos_abi_version(), FORMA_OHOS_ABI_VERSION);
        assert_eq!(FORMA_OHOS_ERR_ABI_MISMATCH, -10);
        assert_eq!(forma_ohos_abi_handshake(3), 0);
        for bad in [0u32, 1, 2, 4, u32::MAX] {
            assert_eq!(
                forma_ohos_abi_handshake(bad),
                FORMA_OHOS_ERR_ABI_MISMATCH,
                "expected mismatch for version={bad}"
            );
        }
    }

    #[test]
    fn capi_set_appearance_switches_pc_dark_high_contrast_and_rejects_invalid() {
        use forma_kernel::{ColorScheme, ContrastMode};
        use forma_platform::harmonyos::HarmonyFormFactor;

        const W: u32 = 320;
        const H: u32 = 240;
        let bytes = (W as usize) * (H as usize) * 4;

        // SAFETY: All pointers reference valid stack/heap buffers or explicit null guards.
        unsafe {
            let sid = u32::try_from(forma_ohos_session_create(W, H, 0xA11A)).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            assert_eq!(
                forma_ohos_session_set_appearance(sid, ptr::null()),
                ERR_NULL_PTR
            );

            // Unaligned pointer guard.
            let mut aligned_buf = [0u32; 8];
            let unaligned =
                aligned_buf.as_mut_ptr().cast::<u8>().add(1) as *const FormaOhosAppearance;
            assert_eq!(
                forma_ohos_session_set_appearance(sid, unaligned),
                ERR_INVALID_ARG
            );

            // Invalid discriminants rejected cleanly.
            for bad in [
                FormaOhosAppearance {
                    form_factor: 2,
                    dark: 0,
                    contrast_mode: 0,
                    reduced_motion: 0,
                },
                FormaOhosAppearance {
                    form_factor: 0,
                    dark: 2,
                    contrast_mode: 0,
                    reduced_motion: 0,
                },
                FormaOhosAppearance {
                    form_factor: 0,
                    dark: 0,
                    contrast_mode: 3,
                    reduced_motion: 0,
                },
                FormaOhosAppearance {
                    form_factor: 0,
                    dark: 0,
                    contrast_mode: 0,
                    reduced_motion: 2,
                },
            ] {
                assert_eq!(
                    forma_ohos_session_set_appearance(sid, &bad),
                    ERR_INVALID_ARG
                );
            }

            let mut out_w = 0u32;
            let mut out_h = 0u32;
            let mut base_rgba = vec![0u8; bytes];
            assert_eq!(
                forma_ohos_session_render_rgba(
                    sid,
                    base_rgba.as_mut_ptr(),
                    base_rgba.len(),
                    &mut out_w,
                    &mut out_h,
                ),
                i64::try_from(bytes).unwrap()
            );

            // Independent Pc2In1 switch (keeping Light + Standard).
            let pc_light = FormaOhosAppearance {
                form_factor: FormaOhosFormFactor::Pc2In1 as u32,
                dark: 0,
                contrast_mode: 0,
                reduced_motion: 0,
            };
            assert_eq!(forma_ohos_session_set_appearance(sid, &pc_light), 0);
            assert_eq!(crate::form_factor(sid).unwrap(), HarmonyFormFactor::Pc2In1);
            let pc_app = crate::theme_appearance(sid).unwrap();
            assert_eq!(pc_app.scheme, ColorScheme::Light);
            assert_eq!(pc_app.contrast, ContrastMode::Standard);
            let pc_recomputes = crate::theme_recompute_count(sid).unwrap();

            // Idempotent repeat does not recompute theme.
            assert_eq!(forma_ohos_session_set_appearance(sid, &pc_light), 0);
            assert_eq!(crate::theme_recompute_count(sid).unwrap(), pc_recomputes);

            // Independent High contrast switch (still Light, Pc2In1).
            let pc_high = FormaOhosAppearance {
                form_factor: FormaOhosFormFactor::Pc2In1 as u32,
                dark: 0,
                contrast_mode: 1,
                reduced_motion: 1,
            };
            assert_eq!(forma_ohos_session_set_appearance(sid, &pc_high), 0);
            let high_app = crate::theme_appearance(sid).unwrap();
            assert_eq!(high_app.scheme, ColorScheme::Light);
            assert_eq!(high_app.contrast, ContrastMode::High);
            assert!(high_app.reduced_motion);
            assert!(crate::theme_recompute_count(sid).unwrap() > pc_recomputes);

            // Dark + High + Pc2In1 changes rendered RGBA pixels.
            let pc_dark_high = FormaOhosAppearance {
                form_factor: FormaOhosFormFactor::Pc2In1 as u32,
                dark: 1,
                contrast_mode: 1,
                reduced_motion: 1,
            };
            assert_eq!(forma_ohos_session_set_appearance(sid, &pc_dark_high), 0);
            let mut dark_rgba = vec![0u8; bytes];
            assert_eq!(
                forma_ohos_session_render_rgba(
                    sid,
                    dark_rgba.as_mut_ptr(),
                    dark_rgba.len(),
                    &mut out_w,
                    &mut out_h,
                ),
                i64::try_from(bytes).unwrap()
            );
            assert_ne!(base_rgba, dark_rgba);

            // set_dark_mode preserves form_factor, contrast_mode, and reduced_motion.
            assert_eq!(forma_ohos_session_set_dark_mode(sid, 0), 0);
            assert_eq!(crate::form_factor(sid).unwrap(), HarmonyFormFactor::Pc2In1);
            let preserved = crate::theme_appearance(sid).unwrap();
            assert_eq!(preserved.scheme, ColorScheme::Light);
            assert_eq!(preserved.contrast, ContrastMode::High);
            assert!(preserved.reduced_motion);

            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_get_ax_snapshot_v3_handles_null_short_buf_and_roundtrips_rich_fields() {
        use forma_kernel::{AxRelation, AxStates, LiveRegion, RiskTier};

        // SAFETY: All pointers reference valid stack/heap buffers or explicit null guards.
        unsafe {
            assert_eq!(
                forma_ohos_session_get_ax_snapshot_v3(u32::MAX, ptr::null_mut(), 0),
                ERR_RUNTIME
            );
            let sid = u32::try_from(forma_ohos_session_create(320, 240, 0xA11B)).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            assert_eq!(
                forma_ohos_session_get_ax_snapshot_v3(sid, ptr::null_mut(), 8),
                ERR_NULL_PTR
            );
            let mut tiny = [0xA5u8; 4];
            assert_eq!(
                forma_ohos_session_get_ax_snapshot_v3(
                    sid,
                    tiny.as_mut_ptr(),
                    isize::MAX as usize + 1,
                ),
                ERR_INVALID_ARG
            );

            // Populate all 14 AxStates bits (0..=13), LiveRegion::Assertive, relations, and agent actions.
            let (target_packed_a, target_packed_b) = crate::with_session_engine_mut(sid, |eng| {
                let nodes: Vec<_> = eng.ax().entries().map(|(n, _)| n).collect();
                assert!(nodes.len() >= 3);
                let primary = nodes[0];
                let rel_a = nodes[1];
                let rel_b = nodes[2];
                let all_14 = AxStates::FOCUSED
                    .union(AxStates::DISABLED)
                    .union(AxStates::CHECKED)
                    .union(AxStates::EXPANDED)
                    .union(AxStates::SELECTED)
                    .union(AxStates::REQUIRED)
                    .union(AxStates::READONLY)
                    .union(AxStates::MULTISELECTABLE)
                    .union(AxStates::INVALID)
                    .union(AxStates::BUSY)
                    .union(AxStates::PRESSED)
                    .union(AxStates::INDETERMINATE)
                    .union(AxStates::HAS_POPUP)
                    .union(AxStates::MODAL);
                assert_eq!(all_14.bits(), 0x3FFF);
                eng.set_ax_states(primary, all_14).unwrap();
                eng.set_ax_live(primary, Some(LiveRegion::Assertive));
                eng.set_ax_relation(primary, AxRelation::LabelledBy, Some(rel_a))
                    .unwrap();
                eng.set_ax_relation(primary, AxRelation::Controls, Some(rel_b))
                    .unwrap();
                eng.set_agent_actions(
                    primary,
                    vec![(
                        "confirm".to_owned(),
                        "确认提交".to_owned(),
                        RiskTier::ReversibleMutation,
                    )],
                );
                let pack =
                    |n: forma_kernel::NodeId| (u64::from(n.index) << 32) | u64::from(n.generation);
                (pack(rel_a), pack(rel_b))
            })
            .unwrap();

            let req = forma_ohos_session_get_ax_snapshot_v3(sid, ptr::null_mut(), 0);
            assert!(req > 0, "expected positive required bytes, got {req}");
            let req_usize = usize::try_from(req).unwrap();

            // Short buffer returns ERR_BUFFER_TOO_SMALL without writing a single byte.
            let mut short_buf = vec![0xA5u8; req_usize - 1];
            assert_eq!(
                forma_ohos_session_get_ax_snapshot_v3(sid, short_buf.as_mut_ptr(), short_buf.len(),),
                ERR_BUFFER_TOO_SMALL
            );
            assert!(short_buf.iter().all(|&b| b == 0xA5));

            // Oversized buffer writes exact `req` bytes and leaves trailing sentinel intact.
            let mut full_buf = vec![0x5Au8; req_usize + 16];
            let written =
                forma_ohos_session_get_ax_snapshot_v3(sid, full_buf.as_mut_ptr(), full_buf.len());
            assert_eq!(written, req);
            assert!(full_buf[req_usize..].iter().all(|&b| b == 0x5A));

            let json = std::str::from_utf8(&full_buf[..req_usize]).unwrap();
            assert!(json.contains("\"version\":3"), "json={json}");
            assert!(json.contains("\"states\":16383"), "json={json}");
            assert!(json.contains("\"live_region\":2"), "json={json}");
            let expected_rels = format!(
                "\"relations\":[{{\"rel\":2,\"target\":{target_packed_a}}},{{\"rel\":3,\"target\":{target_packed_b}}}]"
            );
            assert!(json.contains(&expected_rels), "json={json}");
            assert!(
                json.contains(
                    "\"agent_actions\":[{\"name\":\"confirm\",\"description\":\"确认提交\",\"risk\":1}]"
                ),
                "json={json}"
            );

            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_ime_commit_v3_validates_utf8_sentinels_and_updates_caret_selection() {
        const KEYCODE_TAB: i32 = 2049;
        let bad_utf8 = [0xFFu8, 0xFEu8];
        let oversized = vec![b'a'; MAX_TEXT_INPUT_LEN + 1];

        // SAFETY: All pointers reference valid stack/heap buffers or explicit null guards.
        unsafe {
            let sid = u32::try_from(forma_ohos_session_create(320, 240, 0x1337)).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, ptr::null(), 4, -1, -1, -1),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_ime_commit_v3(
                    sid,
                    bad_utf8.as_ptr(),
                    bad_utf8.len(),
                    -1,
                    -1,
                    -1,
                ),
                ERR_INVALID_UTF8
            );
            assert_eq!(
                forma_ohos_session_ime_commit_v3(
                    sid,
                    oversized.as_ptr(),
                    oversized.len(),
                    -1,
                    -1,
                    -1,
                ),
                ERR_INVALID_ARG
            );
            let cjk = "你好";
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, cjk.as_ptr(), cjk.len(), 1, -1, -1),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, cjk.as_ptr(), cjk.len(), 0, -1, 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, cjk.as_ptr(), cjk.len(), 0, 6, 3),
                ERR_INVALID_ARG
            );

            // Unknown session returns ERR_RUNTIME.
            assert_eq!(
                forma_ohos_session_ime_commit_v3(u32::MAX, cjk.as_ptr(), cjk.len(), -1, -1, -1),
                ERR_RUNTIME
            );

            // Focus Quick Note via Tab.
            assert_eq!(forma_ohos_session_on_key(sid, KEYCODE_TAB, 0, 1), 0);
            assert!(forma_ohos_session_tick(sid) >= 0);

            // Empty commit with no active composition returns 0.
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, ptr::null(), 0, 0, -1, -1),
                0
            );

            // Seed non-empty pre-existing text so leaf_start > 0 is exercised.
            let prefix = "ab";
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, prefix.as_ptr(), prefix.len(), -1, -1, -1),
                1
            );
            let pre_geom = crate::with_session_engine_mut(sid, |eng| eng.focused_text_geometry())
                .unwrap()
                .unwrap();
            assert_eq!(pre_geom.text, "ab");
            assert_eq!(pre_geom.caret_byte, Some(2));

            // Composing update at leaf_start=2 sets selection [2, 5) and caret=5.
            let ni = "你";
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, ni.as_ptr(), ni.len(), 3, 0, 3),
                1
            );
            let comp_geom = crate::with_session_engine_mut(sid, |eng| eng.focused_text_geometry())
                .unwrap()
                .unwrap();
            assert_eq!(comp_geom.text, "ab你");
            assert_eq!(comp_geom.caret_byte, Some(5));
            assert_eq!(comp_geom.selection, Some((2, 5)));

            // Composing clear ("", 0, 0, 0) reverts preedit and clears selection while keeping prefix.
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, ptr::null(), 0, 0, 0, 0),
                1
            );
            let cleared_geom =
                crate::with_session_engine_mut(sid, |eng| eng.focused_text_geometry())
                    .unwrap()
                    .unwrap();
            assert_eq!(cleared_geom.text, "ab");
            assert_eq!(cleared_geom.caret_byte, Some(2));
            assert_eq!(cleared_geom.selection, None);

            // Re-enter composing and commit "你好" with mid-string cursor=3 (caret at 2 + 3 = 5).
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, ni.as_ptr(), ni.len(), 3, 0, 3),
                1
            );
            assert_eq!(
                forma_ohos_session_ime_commit_v3(sid, cjk.as_ptr(), cjk.len(), 3, -1, -1),
                1
            );
            let final_geom = crate::with_session_engine_mut(sid, |eng| eng.focused_text_geometry())
                .unwrap()
                .unwrap();
            assert_eq!(final_geom.text, "ab你好");
            assert_eq!(final_geom.caret_byte, Some(5));
            assert_eq!(final_geom.selection, None);

            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_node_content_hooks_register_dispatch_and_clear() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

        static NODE_CONTENT_TEST_LOCK: Mutex<()> = Mutex::new(());
        static LAST_CALL: AtomicI32 = AtomicI32::new(0);
        static LAST_HANDLE: AtomicU64 = AtomicU64::new(0);
        static LAST_WINDOW: AtomicU64 = AtomicU64::new(0);
        static LAST_VIEW: AtomicU64 = AtomicU64::new(0);
        static LAST_Z: AtomicI32 = AtomicI32::new(0);
        static REENTRANT_OK: AtomicI32 = AtomicI32::new(0);

        struct ResetHooksGuard;
        impl Drop for ResetHooksGuard {
            fn drop(&mut self) {
                // SAFETY: Null clears the hook table with no dereference.
                unsafe {
                    let _ = forma_ohos_node_content_register(ptr::null());
                }
            }
        }

        unsafe extern "C" fn mock_mount(
            content_handle: u64,
            window_id: u64,
            view_id: u64,
            x: f32,
            y: f32,
            width: f32,
            height: f32,
            clip_radius: f32,
            z_order: i32,
            hidden: u8,
        ) -> i32 {
            assert_eq!(
                (x, y, width, height, clip_radius, hidden),
                (10.0, 20.0, 300.0, 200.0, 8.0, 0)
            );
            LAST_CALL.store(1, Ordering::SeqCst);
            LAST_HANDLE.store(content_handle, Ordering::SeqCst);
            LAST_WINDOW.store(window_id, Ordering::SeqCst);
            LAST_VIEW.store(view_id, Ordering::SeqCst);
            LAST_Z.store(z_order, Ordering::SeqCst);
            // SAFETY: Proves NODE_CONTENT_HOOKS mutex is released before invoking callback.
            let nested =
                unsafe { forma_ohos_node_content_unmount(content_handle, window_id, view_id) };
            REENTRANT_OK.store(nested, Ordering::SeqCst);
            11
        }

        unsafe extern "C" fn mock_sync(
            content_handle: u64,
            window_id: u64,
            view_id: u64,
            x: f32,
            y: f32,
            width: f32,
            height: f32,
            clip_radius: f32,
            z_order: i32,
            hidden: u8,
        ) -> i32 {
            assert_eq!(
                (x, y, width, height, clip_radius, hidden),
                (5.0, 6.0, 120.0, 80.0, 0.0, 1)
            );
            LAST_CALL.store(2, Ordering::SeqCst);
            LAST_HANDLE.store(content_handle, Ordering::SeqCst);
            LAST_WINDOW.store(window_id, Ordering::SeqCst);
            LAST_VIEW.store(view_id, Ordering::SeqCst);
            LAST_Z.store(z_order, Ordering::SeqCst);
            22
        }

        unsafe extern "C" fn mock_unmount(
            content_handle: u64,
            window_id: u64,
            view_id: u64,
        ) -> i32 {
            LAST_CALL.store(3, Ordering::SeqCst);
            LAST_HANDLE.store(content_handle, Ordering::SeqCst);
            LAST_WINDOW.store(window_id, Ordering::SeqCst);
            LAST_VIEW.store(view_id, Ordering::SeqCst);
            33
        }

        let _lock = NODE_CONTENT_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _reset = ResetHooksGuard;

        // SAFETY: All pointers reference valid stack variables or explicit null/unaligned guards.
        unsafe {
            assert_eq!(forma_ohos_node_content_register(ptr::null()), 0);
            assert_eq!(
                forma_ohos_node_content_mount(1, 2, 3, 0.0, 0.0, 10.0, 10.0, 0.0, 0, 0),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_node_content_sync(1, 2, 3, 0.0, 0.0, 10.0, 10.0, 0.0, 0, 0),
                ERR_RUNTIME
            );
            assert_eq!(forma_ohos_node_content_unmount(1, 2, 3), ERR_RUNTIME);

            let mut align_buf = [0usize; 8];
            let unaligned =
                align_buf.as_mut_ptr().cast::<u8>().add(1) as *const FormaOhosNodeContentHooks;
            assert_eq!(forma_ohos_node_content_register(unaligned), ERR_INVALID_ARG);

            let valid = FormaOhosNodeContentHooks {
                mount: Some(mock_mount),
                sync: Some(mock_sync),
                unmount: Some(mock_unmount),
            };
            assert_eq!(forma_ohos_node_content_register(&valid), 0);

            // Partial-null table returns -1 and leaves previously registered hooks intact.
            let partial = FormaOhosNodeContentHooks {
                mount: Some(mock_mount),
                sync: None,
                unmount: Some(mock_unmount),
            };
            assert_eq!(forma_ohos_node_content_register(&partial), ERR_NULL_PTR);

            // Validation guards.
            assert_eq!(
                forma_ohos_node_content_mount(0, 2, 3, 0.0, 0.0, 10.0, 10.0, 0.0, 0, 0),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_node_content_mount(1, 2, 0, 0.0, 0.0, 10.0, 10.0, 0.0, 0, 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_node_content_mount(1, 2, 3, f32::NAN, 0.0, 10.0, 10.0, 0.0, 0, 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_node_content_mount(1, 2, 3, 0.0, f32::INFINITY, 10.0, 10.0, 0.0, 0, 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_node_content_mount(1, 2, 3, 0.0, 0.0, -1.0, 10.0, 0.0, 0, 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_node_content_sync(1, 2, 3, 0.0, 0.0, 10.0, 10.0, -0.5, 0, 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_node_content_sync(1, 2, 3, 0.0, 0.0, 10.0, 10.0, 0.0, 0, 2),
                ERR_INVALID_ARG
            );
            assert_eq!(forma_ohos_node_content_unmount(0, 2, 3), ERR_NULL_PTR);
            assert_eq!(forma_ohos_node_content_unmount(1, 2, 0), ERR_INVALID_ARG);

            // Live forwarding (mount re-entrantly invokes unmount).
            assert_eq!(
                forma_ohos_node_content_mount(
                    0xAA, 0xBB, 0xCC, 10.0, 20.0, 300.0, 200.0, 8.0, 7, 0
                ),
                11
            );
            assert_eq!(REENTRANT_OK.load(Ordering::SeqCst), 33);
            assert_eq!(
                (
                    LAST_CALL.load(Ordering::SeqCst),
                    LAST_HANDLE.load(Ordering::SeqCst),
                    LAST_WINDOW.load(Ordering::SeqCst),
                    LAST_VIEW.load(Ordering::SeqCst),
                ),
                (3, 0xAA, 0xBB, 0xCC)
            );
            assert_eq!(LAST_Z.load(Ordering::SeqCst), 7);

            assert_eq!(
                forma_ohos_node_content_sync(0x11, 0x22, 0x33, 5.0, 6.0, 120.0, 80.0, 0.0, -3, 1),
                22
            );
            assert_eq!(
                (
                    LAST_CALL.load(Ordering::SeqCst),
                    LAST_HANDLE.load(Ordering::SeqCst),
                    LAST_WINDOW.load(Ordering::SeqCst),
                    LAST_VIEW.load(Ordering::SeqCst),
                    LAST_Z.load(Ordering::SeqCst),
                ),
                (2, 0x11, 0x22, 0x33, -3)
            );

            assert_eq!(forma_ohos_node_content_unmount(0x44, 0x55, 0x66), 33);
            assert_eq!(forma_ohos_node_content_register(ptr::null()), 0);
            assert_eq!(
                forma_ohos_node_content_unmount(0x44, 0x55, 0x66),
                ERR_RUNTIME
            );
        }
    }

    #[test]
    fn capi_on_fold_posture_validates_args() {
        // SAFETY: Test owns its thread-local host session and passes valid scalar args.
        unsafe {
            let sid = forma_ohos_session_create(390, 844, 0xCAFE) as u32;
            assert!(sid > 0);
            assert_eq!(
                forma_ohos_session_on_fold_posture(sid, 2, 0, 0.0, 0.0, 0.0, 0.0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_fold_posture(sid, 1, 9, 0.0, 0.0, 0.0, 0.0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_fold_posture(sid, 1, 2, f32::NAN, 0.0, 10.0, 10.0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_fold_posture(sid, 1, 2, 0.0, 0.0, -1.0, 10.0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_fold_posture(sid, 1, 2, 195.0, 0.0, 0.0, 844.0),
                0
            );
            assert_eq!(
                forma_ohos_session_on_fold_posture(sid, 1, 2, 190.0, 0.0, 10.0, 844.0),
                0
            );
            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_error_contract_returns_negative_codes_without_retired_panic_code() {
        const RETIRED_PANIC_CODE: i32 = -6;
        assert_eq!(ERR_INVALID_UTF8, -7);
        assert_eq!(FORMA_OHOS_ERR_ABI_MISMATCH, -10);
        assert_eq!(forma_ohos_abi_handshake(2), FORMA_OHOS_ERR_ABI_MISMATCH);

        // SAFETY: All pointers reference valid local buffers or explicit null guards.
        unsafe {
            let sid_raw = forma_ohos_session_create(320, 240, 0xD00D);
            assert!(sid_raw > 0);
            let sid = u32::try_from(sid_raw).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            let bad_utf8 = [0xFFu8, 0xFEu8];
            let mut tiny = [0u8; 4];
            let codes = [
                forma_ohos_session_on_avoid_area(sid, ptr::null(), 4),
                forma_ohos_session_set_dark_mode(sid, 2),
                forma_ohos_session_on_text_input(sid, bad_utf8.as_ptr(), bad_utf8.len()),
                forma_ohos_session_get_ax_snapshot_v3(sid, tiny.as_mut_ptr(), tiny.len()),
                forma_ohos_session_close(u32::MAX),
                forma_ohos_abi_handshake(0),
            ];
            assert_eq!(
                codes,
                [
                    ERR_NULL_PTR,
                    ERR_INVALID_ARG,
                    ERR_INVALID_UTF8,
                    ERR_BUFFER_TOO_SMALL,
                    ERR_RUNTIME,
                    FORMA_OHOS_ERR_ABI_MISMATCH,
                ]
            );
            assert!(codes.iter().all(|&c| c != RETIRED_PANIC_CODE));
            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_multi_crease_scale_factor_and_back_press_contract() {
        // SAFETY: Test owns its thread-local host session and passes valid local buffers/scalars.
        unsafe {
            let sid_raw = forma_ohos_session_create(390, 844, 0xCAFE);
            assert!(sid_raw > 0);
            let sid = u32::try_from(sid_raw).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            let creases = br#"[{"left":360,"top":0,"width":24,"height":2200},{"left":744,"top":0,"width":24,"height":2200}]"#;
            assert_eq!(
                forma_ohos_session_on_fold_creases(sid, 1, 2, creases.as_ptr(), creases.len()),
                0
            );
            let preserved = crate::fold_creases(sid).unwrap();
            assert_eq!(preserved.crease_rects.len(), 2);
            assert_eq!(
                forma_ohos_session_on_fold_creases(sid, 1, 2, ptr::null(), 10),
                ERR_NULL_PTR
            );
            let bad_utf8 = [0xFFu8, 0xFEu8];
            assert_eq!(
                forma_ohos_session_on_fold_creases(sid, 1, 2, bad_utf8.as_ptr(), bad_utf8.len()),
                ERR_INVALID_UTF8
            );

            assert_eq!(forma_ohos_session_set_scale_factor(sid, 2.5), 0);
            assert_eq!(
                forma_ohos_session_set_scale_factor(sid, 0.0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_set_scale_factor(sid, f32::NAN),
                ERR_INVALID_ARG
            );

            assert_eq!(forma_ohos_session_on_back_press(sid), 0);
            assert_eq!(forma_ohos_session_on_back_press(u32::MAX), ERR_RUNTIME);
            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_v3_extensions_reject_null_and_preserve_error_codes() {
        const RETIRED_PANIC_CODE: i32 = -6;
        assert_eq!(ERR_INVALID_UTF8, -7);
        assert_eq!(FORMA_OHOS_ERR_ABI_MISMATCH, -10);
        assert_eq!(forma_ohos_abi_version(), 3);

        // SAFETY: Test passes valid stack/heap pointers and explicit null/bounds guards.
        unsafe {
            let sid_raw = forma_ohos_session_create(320, 240, 0xCAFE);
            assert!(sid_raw > 0);
            let sid = u32::try_from(sid_raw).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            // Axis & Hover validation + dispatch.
            assert_eq!(
                forma_ohos_session_on_axis(sid, f32::NAN, 1.0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_axis(sid, 1.0, f32::INFINITY),
                ERR_INVALID_ARG
            );
            assert_eq!(forma_ohos_session_on_axis(sid, 2.5, -10.0), 0);
            assert_eq!(forma_ohos_session_on_axis(u32::MAX, 1.0, 1.0), ERR_RUNTIME);

            assert_eq!(
                forma_ohos_session_on_hover(sid, 2, 10.0, 20.0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_on_hover(sid, 1, f32::NAN, 20.0),
                ERR_INVALID_ARG
            );
            assert_eq!(forma_ohos_session_on_hover(sid, 1, 12.0, 24.0), 0);
            assert_eq!(forma_ohos_session_on_hover(sid, 0, 12.0, 24.0), 0);
            assert_eq!(
                forma_ohos_session_on_hover(u32::MAX, 1, 0.0, 0.0),
                ERR_RUNTIME
            );

            // Multi-touch pointer_batch validation + round-trip.
            assert_eq!(
                forma_ohos_session_pointer_batch(sid, ptr::null(), 1),
                ERR_NULL_PTR
            );
            let pts = [
                FormaOhosTouchPoint {
                    pointer_id: 1,
                    x: 10.0,
                    y: 20.0,
                    pressure: 1.4,
                    kind: 0,
                    reserved: [0; 3],
                },
                FormaOhosTouchPoint {
                    pointer_id: 2,
                    x: 80.0,
                    y: 90.0,
                    pressure: -0.2,
                    kind: 1,
                    reserved: [0; 3],
                },
            ];
            assert_eq!(
                forma_ohos_session_pointer_batch(sid, pts.as_ptr(), 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_pointer_batch(
                    sid,
                    pts.as_ptr(),
                    forma_kernel::MAX_TOUCH_POINTS + 1
                ),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_pointer_batch(sid, pts.as_ptr(), pts.len()),
                0
            );
            let bad_pt = [FormaOhosTouchPoint {
                pointer_id: 3,
                x: 10.0,
                y: 20.0,
                pressure: f32::NAN,
                kind: 0,
                reserved: [0; 3],
            }];
            assert_eq!(
                forma_ohos_session_pointer_batch(sid, bad_pt.as_ptr(), 1),
                ERR_INVALID_ARG
            );

            // Clipboard image_rgba validation + round-trip.
            let img = [255u8, 0, 128, 255, 10, 20, 30, 255];
            assert_eq!(
                forma_ohos_session_clipboard_set_image_rgba(sid, 2, 1, ptr::null(), img.len()),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_clipboard_set_image_rgba(sid, 0, 1, img.as_ptr(), 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_clipboard_set_image_rgba(sid, 2, 1, img.as_ptr(), 4),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_clipboard_set_image_rgba(
                    sid,
                    u32::MAX,
                    u32::MAX,
                    img.as_ptr(),
                    img.len()
                ),
                ERR_OVERFLOW
            );
            assert_eq!(
                forma_ohos_session_clipboard_set_image_rgba(
                    sid,
                    1025,
                    1025,
                    img.as_ptr(),
                    img.len()
                ),
                ERR_OVERFLOW
            );
            assert_eq!(
                forma_ohos_session_clipboard_set_image_rgba(sid, 2, 1, img.as_ptr(), img.len()),
                0
            );

            let mut out_w = 0u32;
            let mut out_h = 0u32;
            assert_eq!(
                forma_ohos_session_clipboard_get_image_rgba(
                    sid,
                    ptr::null_mut(),
                    8,
                    &mut out_w,
                    &mut out_h
                ),
                i64::from(ERR_NULL_PTR)
            );
            assert_eq!(
                forma_ohos_session_clipboard_get_image_rgba(
                    sid,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut out_h
                ),
                i64::from(ERR_NULL_PTR)
            );
            let mut align_buf = [0u32; 4];
            let unaligned_u32 = align_buf.as_mut_ptr().cast::<u8>().add(1).cast::<u32>();
            assert_eq!(
                forma_ohos_session_clipboard_get_image_rgba(
                    sid,
                    ptr::null_mut(),
                    0,
                    unaligned_u32,
                    &mut out_h
                ),
                i64::from(ERR_INVALID_ARG)
            );
            assert_eq!(
                forma_ohos_session_clipboard_get_image_rgba(
                    sid,
                    ptr::null_mut(),
                    0,
                    &mut out_w,
                    unaligned_u32
                ),
                i64::from(ERR_INVALID_ARG)
            );
            assert_eq!(
                forma_ohos_session_clipboard_get_image_rgba(
                    sid,
                    ptr::null_mut(),
                    0,
                    &mut out_w,
                    &mut out_h
                ),
                8
            );
            assert_eq!((out_w, out_h), (2, 1));
            let mut short_buf = [0xAAu8; 4];
            let mut sw = 99u32;
            let mut sh = 99u32;
            assert_eq!(
                forma_ohos_session_clipboard_get_image_rgba(
                    sid,
                    short_buf.as_mut_ptr(),
                    short_buf.len(),
                    &mut sw,
                    &mut sh
                ),
                i64::from(ERR_BUFFER_TOO_SMALL)
            );
            assert_eq!((sw, sh), (99, 99));
            assert!(short_buf.iter().all(|&b| b == 0xAA));
            let mut out_buf = [0u8; 8];
            assert_eq!(
                forma_ohos_session_clipboard_get_image_rgba(
                    sid,
                    out_buf.as_mut_ptr(),
                    out_buf.len(),
                    &mut out_w,
                    &mut out_h
                ),
                8
            );
            assert_eq!(out_buf, img);
            assert_eq!((out_w, out_h), (2, 1));

            // UDMF payload validation helper (honest: does not claim UDMF_DRAG_DROP capability).
            assert_eq!(
                forma_ohos_udmf_validate_payload(ptr::null(), 4, ptr::null(), 0, 0.0, 0.0),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_udmf_validate_payload(ptr::null(), 0, ptr::null(), 0, 0.0, 0.0),
                ERR_INVALID_ARG
            );
            let nul_text = b"a\0b";
            assert_eq!(
                forma_ohos_udmf_validate_payload(
                    nul_text.as_ptr(),
                    nul_text.len(),
                    ptr::null(),
                    0,
                    0.0,
                    0.0
                ),
                ERR_INVALID_ARG
            );
            let nul_uri = b"file:///tmp/a\0b";
            assert_eq!(
                forma_ohos_udmf_validate_payload(
                    ptr::null(),
                    0,
                    nul_uri.as_ptr(),
                    nul_uri.len(),
                    0.0,
                    0.0
                ),
                ERR_INVALID_ARG
            );
            let bad_utf8 = [0xFFu8, 0xFEu8];
            assert_eq!(
                forma_ohos_udmf_validate_payload(
                    bad_utf8.as_ptr(),
                    bad_utf8.len(),
                    ptr::null(),
                    0,
                    0.0,
                    0.0
                ),
                ERR_INVALID_UTF8
            );
            let text = b"drag";
            let uri = b"file:///tmp/demo.txt";
            assert_eq!(
                forma_ohos_udmf_validate_payload(
                    text.as_ptr(),
                    text.len(),
                    uri.as_ptr(),
                    uri.len(),
                    10.0,
                    20.0
                ),
                0
            );
            let codes = [
                forma_ohos_session_on_axis(sid, f32::NAN, 0.0),
                forma_ohos_session_pointer_batch(sid, ptr::null(), 1),
                forma_ohos_session_clipboard_set_image_rgba(sid, 1025, 1025, img.as_ptr(), 8),
                forma_ohos_udmf_validate_payload(
                    bad_utf8.as_ptr(),
                    bad_utf8.len(),
                    ptr::null(),
                    0,
                    0.0,
                    0.0,
                ),
                forma_ohos_abi_handshake(2),
            ];
            assert!(codes.iter().all(|&c| c != RETIRED_PANIC_CODE));
            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_set_locale_rejects_invalid_utf8_with_err_minus_7() {
        use forma_platform::harmonyos::ime_a11y::a11y_action_code;

        const RETIRED_PANIC_CODE: i32 = -6;
        const KEYCODE_TAB: i32 = 2049;
        let bad_utf8 = [0xFFu8, 0xFEu8];
        let valid_zh = b"zh-hans-cn";
        let valid_ar = b"ar-SA";
        let malformed = b"zh_CN";
        let with_nul = b"en-US\0";
        let with_ws = b" en-US";
        let oversized = vec![b'a'; forma_platform::harmonyos::MAX_LOCALE_TAG_LEN + 1];

        // SAFETY: Test passes valid stack/heap pointers and explicit null/alignment guards.
        unsafe {
            let sid = u32::try_from(forma_ohos_session_create(320, 240, 0xC0DE)).unwrap();
            assert_eq!(forma_ohos_session_mount_demo(sid, 0), 0);

            assert_eq!(
                forma_ohos_session_set_locale(sid, ptr::null(), 5),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_set_locale(sid, valid_zh.as_ptr(), 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_set_locale(sid, bad_utf8.as_ptr(), bad_utf8.len()),
                ERR_INVALID_UTF8
            );
            assert_eq!(ERR_INVALID_UTF8, -7);
            for invalid in [
                malformed.as_slice(),
                with_nul.as_slice(),
                with_ws.as_slice(),
                oversized.as_slice(),
            ] {
                assert_eq!(
                    forma_ohos_session_set_locale(sid, invalid.as_ptr(), invalid.len()),
                    ERR_INVALID_ARG
                );
            }
            assert_eq!(
                forma_ohos_session_set_locale(u32::MAX, valid_zh.as_ptr(), valid_zh.len()),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_set_locale(sid, valid_zh.as_ptr(), valid_zh.len()),
                0
            );
            assert_eq!(crate::system_locale(sid).unwrap(), "zh-Hans-CN");
            assert_eq!(
                forma_ohos_session_set_locale(sid, valid_ar.as_ptr(), valid_ar.len()),
                0
            );
            assert_eq!(crate::system_locale(sid).unwrap(), "ar-SA");

            // IME cursor rect guards + focused TextInput lookup.
            assert_eq!(
                forma_ohos_session_get_ime_cursor_rect(sid, ptr::null_mut()),
                ERR_NULL_PTR
            );
            let mut align_buf = [0u32; 8];
            let unaligned =
                align_buf.as_mut_ptr().cast::<u8>().add(1) as *mut FormaOhosImeCursorRect;
            assert_eq!(
                forma_ohos_session_get_ime_cursor_rect(sid, unaligned),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_get_ime_cursor_rect(u32::MAX, align_buf.as_mut_ptr().cast()),
                ERR_RUNTIME
            );
            let sentinel = FormaOhosImeCursorRect {
                x: 99.0,
                y: 88.0,
                width: 77.0,
                height: 66.0,
            };
            let mut rect = sentinel;
            // Before focusing a text input, returns 0 without mutating output.
            assert_eq!(forma_ohos_session_get_ime_cursor_rect(sid, &mut rect), 0);
            assert_eq!(rect, sentinel);

            // Focus Quick Note via Tab and tick so geometry is populated.
            assert_eq!(forma_ohos_session_on_key(sid, KEYCODE_TAB, 0, 1), 0);
            assert!(forma_ohos_session_tick(sid) >= 0);
            assert_eq!(forma_ohos_session_get_ime_cursor_rect(sid, &mut rect), 1);
            assert!(rect.x.is_finite() && rect.y.is_finite());
            assert!(rect.width >= 0.0 && rect.height > 0.0);

            // AccessibilityProvider action dispatch guards + round-trip.
            let ax_json = crate::accessibility_snapshot_v3(sid).unwrap();
            let id_marker = "\"id\":";
            let id_start = ax_json.find(id_marker).unwrap() + id_marker.len();
            let id_end = ax_json[id_start..]
                .find(',')
                .map(|off| id_start + off)
                .unwrap();
            let any_id: u64 = ax_json[id_start..id_end].parse().unwrap();

            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    sid,
                    any_id,
                    a11y_action_code::SET_TEXT,
                    ptr::null(),
                    4
                ),
                ERR_NULL_PTR
            );
            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    sid,
                    any_id,
                    a11y_action_code::SET_TEXT,
                    bad_utf8.as_ptr(),
                    bad_utf8.len()
                ),
                ERR_INVALID_UTF8
            );
            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    sid,
                    any_id,
                    a11y_action_code::SET_TEXT,
                    ptr::null(),
                    0
                ),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_ax_perform_action(sid, any_id, 0xFFFF, ptr::null(), 0),
                ERR_INVALID_ARG
            );
            let big_text = vec![b'x'; MAX_TEXT_INPUT_LEN + 1];
            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    sid,
                    any_id,
                    a11y_action_code::SET_TEXT,
                    big_text.as_ptr(),
                    big_text.len()
                ),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    u32::MAX,
                    any_id,
                    a11y_action_code::CLICK,
                    ptr::null(),
                    0
                ),
                ERR_RUNTIME
            );
            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    sid,
                    (999u64 << 32) | 1,
                    a11y_action_code::CLICK,
                    ptr::null(),
                    0
                ),
                0
            );
            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    sid,
                    any_id,
                    a11y_action_code::GAIN_FOCUS,
                    ptr::null(),
                    0
                ),
                1
            );
            assert_eq!(
                forma_ohos_session_ax_perform_action(
                    sid,
                    any_id,
                    a11y_action_code::CLEAR_FOCUS,
                    ptr::null(),
                    0
                ),
                1
            );
            let codes = [
                forma_ohos_session_set_locale(sid, bad_utf8.as_ptr(), bad_utf8.len()),
                forma_ohos_session_get_ime_cursor_rect(sid, ptr::null_mut()),
                forma_ohos_session_ax_perform_action(
                    sid,
                    any_id,
                    a11y_action_code::SET_TEXT,
                    bad_utf8.as_ptr(),
                    bad_utf8.len(),
                ),
            ];
            assert!(codes.iter().all(|&c| c != RETIRED_PANIC_CODE));
            assert_eq!(forma_ohos_session_close(sid), 0);
        }
    }

    #[test]
    fn capi_validate_locale_is_stateless_and_rejects_bad_tags() {
        let valid_zh = b"zh-Hans-CN";
        let valid_en = b"en-US";
        let bad_utf8 = [0xFFu8, 0xFEu8];
        let underscore = b"zh_CN";
        let with_nul = b"en-US\0";
        let with_ws = b" en-US";
        let oversized = vec![b'a'; forma_platform::harmonyos::MAX_LOCALE_TAG_LEN + 1];

        // SAFETY: Valid stack/heap buffers or explicit null guards; requires no live session.
        unsafe {
            assert_eq!(forma_ohos_validate_locale(ptr::null(), 5), ERR_NULL_PTR);
            assert_eq!(
                forma_ohos_validate_locale(valid_en.as_ptr(), 0),
                ERR_INVALID_ARG
            );
            assert_eq!(
                forma_ohos_validate_locale(bad_utf8.as_ptr(), bad_utf8.len()),
                ERR_INVALID_UTF8
            );
            assert_eq!(ERR_INVALID_UTF8, -7);
            for bad in [
                underscore.as_slice(),
                with_nul.as_slice(),
                with_ws.as_slice(),
                oversized.as_slice(),
            ] {
                assert_eq!(
                    forma_ohos_validate_locale(bad.as_ptr(), bad.len()),
                    ERR_INVALID_ARG
                );
            }
            assert_eq!(
                forma_ohos_validate_locale(valid_zh.as_ptr(), valid_zh.len()),
                0
            );
            assert_eq!(
                forma_ohos_validate_locale(valid_en.as_ptr(), valid_en.len()),
                0
            );
        }
    }

    #[test]
    fn capi_pc_window_hooks_register_validates_and_routes_through_pc_ffi() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

        use forma_kernel::FormaError;
        use forma_platform::harmonyos::HarmonyFormFactor;
        use forma_platform::harmonyos::desktop_2in1::{
            OhosCreateWindowConfig, PcMultiWindowManager,
        };
        use forma_platform::harmonyos::pc_ffi::{
            set_window_decor_visible, set_window_decor_visible_for_form_factor,
        };
        use forma_runtime::WindowId;

        static PC_HOOK_TEST_LOCK: Mutex<()> = Mutex::new(());
        static NEXT_WIN_ID: AtomicU64 = AtomicU64::new(50);
        static LAST_DESTROYED: AtomicU64 = AtomicU64::new(0);
        static LAST_DECOR_WIN: AtomicI32 = AtomicI32::new(0);
        static LAST_DECOR_VISIBLE: AtomicI32 = AtomicI32::new(-1);

        struct ResetPcHooksGuard;
        impl Drop for ResetPcHooksGuard {
            fn drop(&mut self) {
                // SAFETY: Null clears the hook table without dereferencing.
                unsafe {
                    let _ = forma_ohos_pc_window_hooks_register(ptr::null());
                }
            }
        }

        unsafe extern "C" fn mock_create(
            name_ptr: *const u8,
            name_len: usize,
            _window_type: i32,
            parent_id: i64,
            display_id: i64,
            decor_enabled: u8,
            title_ptr: *const u8,
            title_len: usize,
            width_px: u32,
            height_px: u32,
        ) -> i64 {
            assert!(!name_ptr.is_null() && name_len > 0);
            assert_eq!((parent_id, display_id, decor_enabled), (1, 0, 1));
            assert!(!title_ptr.is_null() && title_len > 0);
            assert_eq!((width_px, height_px), (640, 480));
            NEXT_WIN_ID.fetch_add(1, Ordering::SeqCst) as i64
        }

        unsafe extern "C" fn mock_destroy(
            window_id: u64,
            name_ptr: *const u8,
            name_len: usize,
        ) -> i32 {
            assert!(!name_ptr.is_null() && name_len > 0);
            LAST_DESTROYED.store(window_id, Ordering::SeqCst);
            0
        }

        unsafe extern "C" fn mock_decor(window_id: i32, visible: u8) -> i32 {
            LAST_DECOR_WIN.store(window_id, Ordering::SeqCst);
            LAST_DECOR_VISIBLE.store(i32::from(visible), Ordering::SeqCst);
            0
        }

        let _lock = PC_HOOK_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _reset = ResetPcHooksGuard;

        // SAFETY: All pointers reference valid stack storage or explicit null/unaligned guards.
        unsafe {
            assert_eq!(forma_ohos_pc_window_hooks_register(ptr::null()), 0);
            assert!(matches!(
                set_window_decor_visible(1, false),
                Err(FormaError::CapabilityDenied { .. })
            ));

            let mut align_buf = [0usize; 8];
            let unaligned =
                align_buf.as_mut_ptr().cast::<u8>().add(1) as *const FormaOhosPcWindowHooks;
            assert_eq!(
                forma_ohos_pc_window_hooks_register(unaligned),
                ERR_INVALID_ARG
            );

            let valid = FormaOhosPcWindowHooks {
                create_window: Some(mock_create),
                destroy_window: Some(mock_destroy),
                set_window_decor_visible: Some(mock_decor),
            };
            assert_eq!(forma_ohos_pc_window_hooks_register(&valid), 0);

            // Partial-null table returns ERR_NULL_PTR and does not clobber existing hooks.
            let partial = FormaOhosPcWindowHooks {
                create_window: Some(mock_create),
                destroy_window: None,
                set_window_decor_visible: Some(mock_decor),
            };
            assert_eq!(forma_ohos_pc_window_hooks_register(&partial), ERR_NULL_PTR);

            let mut cfg = OhosCreateWindowConfig::dialog("inspector", 640, 480);
            cfg.parent_id = Some(1);
            cfg.display_id = Some(0);
            cfg.decor_enabled = true;
            cfg.title = Some("Inspector".to_owned());

            let mut pc = PcMultiWindowManager::new(HarmonyFormFactor::Pc2In1);
            let wid = pc.create_window_native(cfg).unwrap();
            assert_eq!(wid, WindowId(50));
            set_window_decor_visible(50, false).unwrap();
            assert_eq!(LAST_DECOR_WIN.load(Ordering::SeqCst), 50);
            assert_eq!(LAST_DECOR_VISIBLE.load(Ordering::SeqCst), 0);
            assert!(matches!(
                set_window_decor_visible_for_form_factor(HarmonyFormFactor::Mobile, 50, true),
                Err(FormaError::CapabilityDenied { .. })
            ));
            pc.close_window_native(wid).unwrap();
            assert_eq!(LAST_DESTROYED.load(Ordering::SeqCst), 50);

            // Null clears hooks again.
            assert_eq!(forma_ohos_pc_window_hooks_register(ptr::null()), 0);
            assert!(matches!(
                set_window_decor_visible(50, false),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
    }
}

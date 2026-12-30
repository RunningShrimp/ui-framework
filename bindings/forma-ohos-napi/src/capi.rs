//! Sound C-ABI bridge over [`crate`] for HarmonyOS `OH_NativeXComponent`.
//!
//! Isolated in its own module so `src/lib.rs` remains strictly `#![deny(unsafe_code)]`.
//! Every exported function wraps execution in [`std::panic::catch_unwind`] so panics map to
//! `ERR_PANIC` (`-6`) in unwinding builds (`debug` / `cargo test`); `release` and `release-small`
//! profiles enable `panic = "abort"` (matching the workspace root's release-small profile) and therefore abort on panic.
//! All functions check pointers, lengths, and integer conversions strictly, returning negative
//! status codes on error.

#![allow(unsafe_code)]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;

use forma_platform::harmonyos::MAX_CONTINUITY_BYTES;

const ERR_NULL_PTR: i32 = -1;
const ERR_INVALID_ARG: i32 = -2;
const ERR_BUFFER_TOO_SMALL: i32 = -3;
const ERR_RUNTIME: i32 = -4;
const ERR_OVERFLOW: i32 = -5;
const ERR_PANIC: i32 = -6;
const ERR_INVALID_UTF8: i32 = -7;

const FORMA_OHOS_ABI_VERSION: u32 = 2;

const MAX_AVOID_AREA_JSON_LEN: usize = 4096;
const MAX_TEXT_INPUT_LEN: usize = 4096;
const ALLOWED_ROUTES: &[&str] = &["/", "/home", "/detail"];

fn catch_i32<F: FnOnce() -> i32>(f: F) -> i32 {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(ERR_PANIC)
}

fn catch_i64<F: FnOnce() -> i64>(f: F) -> i64 {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| i64::from(ERR_PANIC))
}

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
    catch_i32(|| match crate::create_session(width, height, surface_ptr) {
        Ok(id) => i32::try_from(id).unwrap_or(ERR_OVERFLOW),
        Err(_) => ERR_RUNTIME,
    })
}

/// Close a live FormaUI HarmonyOS session (`0` on success, `< 0` if missing or on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_close(session_id: u32) -> i32 {
    catch_i32(|| match crate::close_session(session_id) {
        Ok(true) => 0,
        Ok(false) | Err(_) => ERR_RUNTIME,
    })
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
    catch_i32(|| match crate::resize_session(session_id, width, height) {
        Ok(()) => 0,
        Err(_) => ERR_RUNTIME,
    })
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
    catch_i32(
        || match crate::dispatch_pointer(session_id, kind, x, y, button) {
            Ok(()) => 0,
            Err(_) => ERR_RUNTIME,
        },
    )
}

/// Advance a live session by one P0–P7 frame and return its frame counter (`< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_tick(session_id: u32) -> i64 {
    catch_i64(|| match crate::tick_session(session_id) {
        Ok(frame) => i64::try_from(frame).unwrap_or_else(|_| i64::from(ERR_OVERFLOW)),
        Err(_) => i64::from(ERR_RUNTIME),
    })
}

/// Toggle HarmonyOS mobile light/dark theme (`dark`: `0` = light, `1` = dark).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_set_dark_mode(session_id: u32, dark: u8) -> i32 {
    catch_i32(|| {
        let Some(is_dark) = decode_bool_flag(dark) else {
            return ERR_INVALID_ARG;
        };
        match crate::set_dark_mode(session_id, is_dark) {
            Ok(()) => 0,
            Err(_) => ERR_RUNTIME,
        }
    })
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
    catch_i32(|| {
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
    })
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
    catch_i32(|| {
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
    })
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
    catch_i32(|| {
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
    })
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
    catch_i32(|| {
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
    })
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
    catch_i32(|| {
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
    })
}

/// Mount (or re-mount) the styled FormaUI `FUIC v2` demo scene on a live session.
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_mount_demo(session_id: u32, dark: u8) -> i32 {
    catch_i32(|| {
        let Some(is_dark) = decode_bool_flag(dark) else {
            return ERR_INVALID_ARG;
        };
        match crate::mount_demo(session_id, is_dark) {
            Ok(()) => 0,
            Err(_) => ERR_RUNTIME,
        }
    })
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
    catch_i64(|| {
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
    })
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
    catch_i64(|| {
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
    })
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
    catch_i32(|| {
        let bytes = match validate_read_slice(data_ptr, data_len, MAX_CONTINUITY_BYTES) {
            Ok(slice) => slice,
            Err(code) => return code,
        };
        match crate::restore_continuity_fhmc(session_id, bytes, ALLOWED_ROUTES) {
            Ok(_) => 0,
            Err(_) => ERR_RUNTIME,
        }
    })
}

/// Return the live accessibility node count for a session (`< 0` on error).
///
/// # Safety
/// Must be called on the UI thread that owns the thread-local [`crate::OhosNapiHost`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forma_ohos_session_ax_count(session_id: u32) -> i64 {
    catch_i64(|| match crate::accessibility_node_count(session_id) {
        Ok(count) => i64::try_from(count).unwrap_or_else(|_| i64::from(ERR_OVERFLOW)),
        Err(_) => i64::from(ERR_RUNTIME),
    })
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
    fn capi_exports_abi_version_two() {
        assert_eq!(forma_ohos_abi_version(), 2);
        assert_eq!(forma_ohos_abi_version(), FORMA_OHOS_ABI_VERSION);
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
}

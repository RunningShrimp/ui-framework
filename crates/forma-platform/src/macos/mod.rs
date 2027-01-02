//! FormaUI macOS(Cocoa)平台后端(ADR-008)。
//!
//! 分层:
//! - [`bridge`]:内核 `OsShellBridge` 的 macOS 实现意图队列(E-M12j);
//! - [`ffi`]:AppKit 绑定的全部 `unsafe`(本 crate 是 workspace 内唯一允许破例处);
//! - [`surface`]:安全逻辑——`Surface` 事件泵、`PresentTarget` 帧提交、NSEvent 翻译。
//!
//! 用法(示例见 `examples/window.rs`):
//! `MacSurface::new(mtm)` → `UnifiedHostLoop::new(surface)` → `step_once`。

#[cfg(target_os = "macos")]
mod bridge;
#[cfg(target_os = "macos")]
mod ffi;
#[cfg(not(target_arch = "wasm32"))]
pub mod hybrid;
#[cfg(target_os = "macos")]
mod surface;
mod vsync;

#[cfg(target_os = "macos")]
pub use bridge::MacShellBridge;
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub use ffi::{
    MacAxNodeSnapshot, MacTrayMenuEntrySnapshot, MacTrayStateSnapshot, attach_layer,
    ax_probe_voiceover_and_parent_cycle, dnd_probe_feed_sequence, dnd_probe_start_drag,
    ime_probe_attributed_substring, ime_probe_character_index_for_point,
    ime_probe_conforms_to_client, ime_probe_do_command_by_selector, ime_probe_first_rect,
    ime_probe_has_marked_text, ime_probe_insert_text, ime_probe_insert_text_with_range,
    ime_probe_marked_range, ime_probe_selected_range, ime_probe_set_marked_text,
    ime_probe_set_marked_text_with_range, ime_probe_unmark_text, ime_probe_valid_attributes,
    make_metal_layer, pasteboard_probe_decode_bitmap_rep, pasteboard_probe_roundtrip_unique,
};
#[cfg(target_os = "macos")]
pub use ffi::{peak_resident_bytes, resident_bytes};
#[cfg(target_os = "macos")]
pub use surface::{MacSurface, POLL_INTERVAL};
pub use vsync::{MacVsyncDriver, MacVsyncFfi};

/// 主线程标记(M7:窗口宿主示例经本 crate 取用,不新增 objc2 依赖面)。
#[cfg(target_os = "macos")]
pub use objc2::MainThreadMarker;

/// 本平台后端是否在当前目标可用(非 macOS 目标编译为空壳,保证 workspace 跨平台构建)。
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "macos");

/// 查询 macOS 首选系统区域（`CFLocaleCopyPreferredLanguages` → POSIX env → `"en-US"`）。
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Some(raw) = ffi::query_system_locale()
            && let Some(tag) = crate::common::locale::normalize_bcp47_tag(&raw)
        {
            return tag;
        }
        crate::common::locale::query_posix_env_locale()
            .unwrap_or_else(|| crate::common::locale::FALLBACK_LOCALE.to_owned())
    }
    #[cfg(not(target_os = "macos"))]
    {
        crate::common::locale::FALLBACK_LOCALE.to_owned()
    }
}

/// Query macOS display subpixel geometry (`SPEC-V6-05-R3`, `IC-02`).
///
/// Modern AppKit does not expose hardware RGB/BGR stripe geometry and defaults to grayscale
/// smoothing, so without an explicit override this honestly falls back to `Grayscale` with
/// `fallback_diagnostic = true`.
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
#[must_use]
pub fn query_display_subpixel_info() -> crate::DisplaySubpixelInfo {
    let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
    crate::common::resolve_display_subpixel_info(None, None, env_val.as_deref())
}

/// Apply macOS display subpixel configuration (or an explicit override) to a [`forma_render::CpuBackend`].
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub fn configure_cpu_subpixel_order(
    backend: &mut forma_render::CpuBackend,
    explicit: Option<forma_render::subpixel::SubpixelOrder>,
) -> crate::DisplaySubpixelInfo {
    let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
    let info = crate::common::resolve_display_subpixel_info(None, explicit, env_val.as_deref());
    crate::common::apply_subpixel_order(backend, info)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    /// Real `MacSurface` capability honesty check; non-macOS hosts cannot instantiate AppKit
    /// `MainThreadMarker`, and `cargo test` worker threads on macOS also skip if off main thread.
    #[test]
    fn platform_capabilities_never_fake_ok() {
        let Some(mtm) = super::MainThreadMarker::new() else {
            eprintln!(
                "skipping MacSurface::new test off main thread (covered by macos_main_thread)"
            );
            return;
        };
        let mut s = super::MacSurface::new(mtm);
        crate::shell::assert_all_os_shell_denied(&mut s);
    }
}

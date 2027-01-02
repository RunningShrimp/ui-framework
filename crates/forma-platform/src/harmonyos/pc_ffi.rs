//! HarmonyOS PC `2in1` 原生窗口管理与 UDMF 安全外观层（`SPEC-V4-02-R2`）。
//!
//! 本模块保持 100% 安全 Rust（零 `unsafe`）：
//! - 在 `aarch64-unknown-linux-ohos` 目标上委托 [`crate::harmonyos::ffi`] 中基于
//!   `dlopen`/`dlsym` 懒加载的 `libnative_window_manager.so` 与 `libudmf.so` 绑定，
//!   避免 `COMPAT_API="12"` 下引入 API 13+/15+ 硬 `DT_NEEDED` 依赖；
//! - 在非 OHOS 目标上诚实返回 [`FormaError::CapabilityDenied`]；
//! - `set_window_decor_visible` 在注册了 [`OhosPcWindowHooks`] 时委托原生回调，未注册时诚实返回
//!   [`FormaError::CapabilityDenied`]（`setWindowDecorVisible` 仅存在于 ArkTS `@ohos.window`）。

use std::sync::{Arc, Mutex, PoisonError};

use forma_kernel::FormaError;
use forma_runtime::capability_denied;

use crate::harmonyos::desktop_2in1::{OhosCreateWindowConfig, UdmfDropPayload};
use crate::harmonyos::framebuffer::HarmonyFormFactor;
use crate::harmonyos::stage::HarmonySafeInsets;

/// `OH_WindowManager_*` 扩展标识（懒加载 `libnative_window_manager.so`，API 15+）。
pub const OHOS_WINDOW_MANAGER_EXT: &str = "harmonyos.pc.window_manager";
/// `setWindowDecorVisible` 扩展标识（仅 ArkTS `@ohos.window` 提供）。
pub const OHOS_WINDOW_DECOR_EXT: &str = "harmonyos.pc.window_decor";
/// `OH_UdmfData_*` / `OH_Uds*` 扩展标识（懒加载 `libudmf.so`，核心 API 12+ / FileUri API 13+）。
pub const OHOS_UDMF_EXT: &str = "harmonyos.pc.udmf";
/// `OH_Pasteboard_*` 扩展标识（懒加载 `libpasteboard.so`，API 13+）。
pub const OHOS_PASTEBOARD_EXT: &str = "harmonyos.pasteboard";

/// Pure-safe host/test pasteboard bridge mirroring `OhosNodeContentBridge` (`SPEC-V5-05-R3`).
pub trait OhosClipboardBridge: Send + Sync {
    /// Read rich clipboard payload from system pasteboard.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] on missing permission/service or
    /// [`FormaError::InvalidOperation`] on malformed payloads.
    fn read_payload(&self) -> Result<forma_kernel::ClipboardPayload, FormaError>;

    /// Write validated rich clipboard payload to system pasteboard.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if unsupported or denied, or
    /// [`FormaError::InvalidOperation`] on invalid payloads or OS error.
    fn write_payload(&self, payload: &forma_kernel::ClipboardPayload) -> Result<(), FormaError>;
}

/// Map HarmonyOS `OH_Pasteboard` error codes honestly (`201`/`801` -> `CapabilityDenied`).
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) fn map_pasteboard_err_code(rc: i32, op: &str) -> FormaError {
    match rc {
        // ERR_PERMISSION_ERROR = 201, ERR_DEVICE_NOT_SUPPORTED = 801 (oh_pasteboard_err_code.h).
        201 | 801 => capability_denied(OHOS_PASTEBOARD_EXT, format!("{op} denied rc={rc}")),
        _ => FormaError::InvalidOperation {
            reason: format!("{op} failed rc={rc}"),
        },
    }
}

/// Guard-first outcome handler for `OH_Pasteboard_GetData` (`SPEC-V6-01-R6`).
///
/// If `status != 0`, drops `guard` (destroying any non-null `OH_UdmfData*`) before returning
/// [`map_pasteboard_err_code`]. If `status == 0`, returns `Ok(None)` for null or `Ok(Some(guard))`
/// for non-null data.
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) fn destroy_udmf_on_err_if_nonnull<G>(
    status: i32,
    guard: Option<G>,
    op: &str,
) -> Result<Option<G>, FormaError> {
    if status != 0 {
        drop(guard);
        return Err(map_pasteboard_err_code(status, op));
    }
    Ok(guard)
}

/// Co-resident `(plain_text, html, file_uris)` extracted from UDMF records.
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) type DecodedUdmfFields = (Option<String>, Option<String>, Vec<String>);

/// Collect plain text, HTML, and file URIs from UDMF records without early `continue`,
/// preserving co-resident representations and capping total scanned records at `uri_cap + 2`.
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) fn collect_udmf_records<R: Copy>(
    records: &[R],
    uri_cap: usize,
    mut read_plain: impl FnMut(R) -> Result<Option<String>, FormaError>,
    mut read_html: impl FnMut(R) -> Result<Option<String>, FormaError>,
    mut read_uri: impl FnMut(R) -> Result<Option<String>, FormaError>,
) -> Result<DecodedUdmfFields, FormaError> {
    let limit = records.len().min(uri_cap.saturating_add(2));
    let mut out_text: Option<String> = None;
    let mut out_html: Option<String> = None;
    let mut out_uris: Vec<String> = Vec::new();
    for &rec in &records[..limit] {
        if out_text.is_none()
            && let Some(text) = read_plain(rec)?
        {
            out_text = Some(text);
        }
        if out_html.is_none()
            && let Some(html) = read_html(rec)?
        {
            out_html = Some(html);
        }
        if out_uris.len() < uri_cap
            && let Some(uri) = read_uri(rec)?
        {
            out_uris.push(uri);
        }
    }
    Ok((out_text, out_html, out_uris))
}

/// 校验当前设备形态是否允许 UDMF 跨窗口拖放（仅 `Pc2In1` 支持，`Mobile` 诚实拒绝）。
///
/// # Errors
/// 非 `Pc2In1` 形态返回 [`FormaError::CapabilityDenied`]。
pub fn validate_udmf_drag_allowed(
    form_factor: crate::harmonyos::framebuffer::HarmonyFormFactor,
) -> Result<(), FormaError> {
    if form_factor != crate::harmonyos::framebuffer::HarmonyFormFactor::Pc2In1 {
        return Err(capability_denied(
            OHOS_UDMF_EXT,
            "UDMF drag-drop is only supported on HarmonyOS PC 2in1",
        ));
    }
    Ok(())
}

fn validate_ohos_image_rgba_budget(
    payload: &forma_kernel::ClipboardPayload,
) -> Result<(), FormaError> {
    if let Some(img) = payload.image_rgba.as_ref()
        && img.rgba.len() > forma_kernel::MAX_CLIPBOARD_BYTES
    {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "OHOS clipboard image exceeds MAX_CLIPBOARD_BYTES ({} > {})",
                img.rgba.len(),
                forma_kernel::MAX_CLIPBOARD_BYTES
            ),
        });
    }
    Ok(())
}

/// Read HarmonyOS clipboard payload using an optional injected [`OhosClipboardBridge`].
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] when detached off-OHOS, missing
/// `ohos.permission.READ_PASTEBOARD` (`rc=201`), or when `libpasteboard.so` is unavailable.
pub fn read_pasteboard_payload_with(
    _form_factor: crate::harmonyos::framebuffer::HarmonyFormFactor,
    bridge: Option<&dyn OhosClipboardBridge>,
) -> Result<forma_kernel::ClipboardPayload, FormaError> {
    if let Some(b) = bridge {
        let payload = b.read_payload()?;
        crate::common::drag_drop::validate_platform_clipboard_payload(&payload)?;
        validate_ohos_image_rgba_budget(&payload)?;
        return Ok(payload);
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        crate::harmonyos::ffi::ohos_read_pasteboard_payload()
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        Err(capability_denied(OHOS_PASTEBOARD_EXT, NON_OHOS_REASON))
    }
}

/// 读取 HarmonyOS 剪贴板富载荷（非 OHOS 或缺乏 `libpasteboard.so` 时诚实返回 `CapabilityDenied`）。
///
/// # Errors
/// 目标/符号不可用时返回 [`FormaError::CapabilityDenied`]。
pub fn read_pasteboard_payload(
    form_factor: crate::harmonyos::framebuffer::HarmonyFormFactor,
) -> Result<forma_kernel::ClipboardPayload, FormaError> {
    read_pasteboard_payload_with(form_factor, None)
}

/// Write HarmonyOS clipboard payload using an optional injected [`OhosClipboardBridge`].
///
/// Supports plain text, API 12 HTML (`OH_UdsHtml`), API 13+ file URIs (`OH_UdsFileUri`),
/// and validated `image_rgba` (`<= MAX_CLIPBOARD_BYTES`) when a host/test
/// [`OhosClipboardBridge`] is supplied; unbridged native `OH_Pasteboard` still honestly
/// denies `image_rgba` until `OH_PixelmapNative` conversion is wired.
///
/// # Errors
/// Invalid/NUL/oversized payloads return [`FormaError::InvalidOperation`];
/// unbridged `image_rgba`, missing symbols, or off-OHOS detached calls return [`FormaError::CapabilityDenied`].
pub fn write_pasteboard_payload_with(
    _form_factor: crate::harmonyos::framebuffer::HarmonyFormFactor,
    payload: &forma_kernel::ClipboardPayload,
    bridge: Option<&dyn OhosClipboardBridge>,
) -> Result<(), FormaError> {
    crate::common::drag_drop::validate_platform_clipboard_payload(payload)?;
    validate_ohos_image_rgba_budget(payload)?;
    if let Some(b) = bridge {
        return b.write_payload(payload);
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        if payload.image_rgba.is_some() {
            return Err(capability_denied(
                OHOS_PASTEBOARD_EXT,
                "OH_UdsPixelMap requires OH_PixelmapNative bridge",
            ));
        }
        crate::harmonyos::ffi::ohos_write_pasteboard_payload(payload)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        Err(capability_denied(OHOS_PASTEBOARD_EXT, NON_OHOS_REASON))
    }
}

/// 写入 HarmonyOS 剪贴板富载荷（拒绝不支持的 `image_rgba` 或缺失 `libpasteboard.so`）。
///
/// # Errors
/// 载荷非法返回 [`FormaError::InvalidOperation`]；
/// 目标/符号/表示不可用返回 [`FormaError::CapabilityDenied`]。
pub fn write_pasteboard_payload(
    form_factor: crate::harmonyos::framebuffer::HarmonyFormFactor,
    payload: &forma_kernel::ClipboardPayload,
) -> Result<(), FormaError> {
    write_pasteboard_payload_with(form_factor, payload, None)
}

#[cfg(not(all(target_os = "linux", target_env = "ohos")))]
const NON_OHOS_REASON: &str = "HarmonyOS PC 原生窗口/UDMF FFI 仅在 aarch64-unknown-linux-ohos 可用";

/// 对应 `WindowManager_Rect` 的纯安全矩形（单位：`px`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OhosWindowRect {
    /// 左上角 X（px）。
    pub pos_x: i32,
    /// 左上角 Y（px）。
    pub pos_y: i32,
    /// 宽度（px）。
    pub width: u32,
    /// 高度（px）。
    pub height: u32,
}

/// 对应 `WindowManager_WindowProperties` 的纯安全窗口属性快照。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OhosWindowProperties {
    /// 窗口外框矩形。
    pub window_rect: OhosWindowRect,
    /// 可绘制区域矩形。
    pub drawable_rect: OhosWindowRect,
    /// 窗口类型原始枚举值（`0 = APP`, `1 = MAIN`, `8 = FLOAT`, `16 = DIALOG`）。
    pub window_type: i32,
    /// 是否全屏。
    pub is_fullscreen: bool,
    /// 是否沉浸布局全屏。
    pub is_layout_fullscreen: bool,
    /// 是否可获焦。
    pub focusable: bool,
    /// 是否可触控。
    pub touchable: bool,
    /// 窗口 ID。
    pub window_id: u32,
    /// 所在屏幕 ID。
    pub display_id: u32,
}

/// 查询指定窗口的原生属性（`OH_WindowManager_GetWindowProperties`，API 15+）。
///
/// # Errors
/// 非 OHOS 目标或 `libnative_window_manager.so` 不可用时返回 [`FormaError::CapabilityDenied`]；
/// 参数非法或原生接口返回非零错误码时返回 [`FormaError::InvalidOperation`]。
pub fn query_window_properties(window_id: i32) -> Result<OhosWindowProperties, FormaError> {
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        crate::harmonyos::ffi::pc_query_window_properties(window_id)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        let _ = window_id;
        Err(capability_denied(OHOS_WINDOW_MANAGER_EXT, NON_OHOS_REASON))
    }
}

/// 查询指定窗口与类型的避让区域（`OH_WindowManager_GetWindowAvoidArea`，API 15+）。
///
/// `area_type` 取值对齐 `WindowManager_AvoidAreaType`（`0..=4`）。
///
/// # Errors
/// 非 OHOS 目标或 `libnative_window_manager.so` 不可用时返回 [`FormaError::CapabilityDenied`]；
/// 参数非法或原生接口返回非零错误码时返回 [`FormaError::InvalidOperation`]。
pub fn query_window_avoid_area(
    window_id: i32,
    area_type: i32,
) -> Result<HarmonySafeInsets, FormaError> {
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        crate::harmonyos::ffi::pc_query_window_avoid_area(window_id, area_type)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        let _ = (window_id, area_type);
        Err(capability_denied(OHOS_WINDOW_MANAGER_EXT, NON_OHOS_REASON))
    }
}

/// HarmonyOS PC `2in1` 原生多窗口与标题栏装饰回调表（`SPEC-V6-03-R3`）。
pub trait OhosPcWindowHooks: Send + Sync {
    /// 创建原生 PC 子窗并返回正整数宿主窗口 ID。
    ///
    /// # Errors
    /// 原生创建失败或被拒时返回 [`FormaError`]。
    fn create_window(&self, config: &OhosCreateWindowConfig) -> Result<u64, FormaError>;

    /// 销毁先前创建的原生 PC 子窗。
    ///
    /// # Errors
    /// 原生销毁失败时返回 [`FormaError`]。
    fn destroy_window(&self, window_id: u64, name: &str) -> Result<(), FormaError>;

    /// 设置窗口标题栏装饰显隐（`setWindowDecorVisible`）。
    ///
    /// # Errors
    /// 原生调用失败或不受支持时返回 [`FormaError`]。
    fn set_window_decor_visible(&self, window_id: i32, visible: bool) -> Result<(), FormaError>;
}

static PC_WINDOW_HOOKS: Mutex<Option<Arc<dyn OhosPcWindowHooks>>> = Mutex::new(None);

/// 注册进程级 HarmonyOS PC 原生多窗口与装饰回调表（替换先前注册）。
pub fn register_pc_window_hooks(hooks: Arc<dyn OhosPcWindowHooks>) {
    let mut guard = PC_WINDOW_HOOKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *guard = Some(hooks);
}

/// 清除已注册的进程级 HarmonyOS PC 原生多窗口与装饰回调表。
pub fn clear_pc_window_hooks() {
    let mut guard = PC_WINDOW_HOOKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *guard = None;
}

/// 读取当前回调表副本（在锁外调用以避免重入死锁）。
pub(crate) fn pc_window_hooks() -> Option<Arc<dyn OhosPcWindowHooks>> {
    PC_WINDOW_HOOKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
pub(crate) fn lock_pc_window_hooks_for_test() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 设置窗口装饰显隐。
///
/// 若已通过 [`register_pc_window_hooks`] 注入 ArkTS `@ohos.window` 回调则委托原生路径；
/// 未注册回调时诚实返回 [`FormaError::CapabilityDenied`]。
///
/// # Errors
/// 未注册原生回调时返回 [`FormaError::CapabilityDenied`]；回调失败时透传错误。
pub fn set_window_decor_visible(window_id: i32, visible: bool) -> Result<(), FormaError> {
    if let Some(hooks) = pc_window_hooks() {
        return hooks.set_window_decor_visible(window_id, visible);
    }
    Err(capability_denied(
        OHOS_WINDOW_DECOR_EXT,
        "setWindowDecorVisible 仅存在于 ArkTS @ohos.window，请注册原生回调或由 EntryAbility.ets 调用",
    ))
}

/// 按设备形态设置窗口装饰显隐（`Mobile` 形态即使已注册回调也显式拒绝）。
///
/// # Errors
/// 非 `Pc2In1` 形态或未注册回调时返回 [`FormaError::CapabilityDenied`]；回调失败时透传错误。
pub fn set_window_decor_visible_for_form_factor(
    form_factor: HarmonyFormFactor,
    window_id: i32,
    visible: bool,
) -> Result<(), FormaError> {
    if form_factor != HarmonyFormFactor::Pc2In1 {
        return Err(capability_denied(
            OHOS_WINDOW_DECOR_EXT,
            "setWindowDecorVisible is only supported on HarmonyOS PC 2in1",
        ));
    }
    set_window_decor_visible(window_id, visible)
}

/// 通过原生 UDMF（`libudmf.so`）对 [`UdmfDropPayload`] 执行往返校验探测。
///
/// # Errors
/// 载荷校验失败或原生 UTF-8/空指针校验失败时返回 [`FormaError::InvalidOperation`]；
/// 非 OHOS 目标、`libudmf.so` 不可用或携带 URI 但缺乏 API 13+ `OH_UdsFileUri` 时
/// 返回 [`FormaError::CapabilityDenied`]。
pub fn udmf_roundtrip_probe(payload: &UdmfDropPayload) -> Result<UdmfDropPayload, FormaError> {
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        crate::harmonyos::ffi::pc_udmf_roundtrip_probe(payload)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        let _ = payload;
        Err(capability_denied(OHOS_UDMF_EXT, NON_OHOS_REASON))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Mutex;

    use forma_kernel::{
        ClipboardPayload, FormaError, ImageBuffer, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_FILE_URIS,
    };

    use super::*;
    use crate::harmonyos::HarmonyFormFactor;

    struct MockOhosClipboard {
        stored: Mutex<ClipboardPayload>,
    }

    impl MockOhosClipboard {
        fn new() -> Self {
            Self {
                stored: Mutex::new(ClipboardPayload::default()),
            }
        }
    }

    impl OhosClipboardBridge for MockOhosClipboard {
        fn read_payload(&self) -> Result<ClipboardPayload, FormaError> {
            Ok(self
                .stored
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone())
        }

        fn write_payload(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
            *self
                .stored
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = payload.clone();
            Ok(())
        }
    }

    #[test]
    fn ohos_clipboard_bridge_roundtrips_plain_html_and_uris() {
        let mock = MockOhosClipboard::new();
        let payload = ClipboardPayload {
            plain_text: Some("hello ohos".to_owned()),
            html: Some("<b>hello ohos</b>".to_owned()),
            image_rgba: None,
            file_uris: vec!["file://media/a.txt".to_owned()],
        };
        write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &payload, Some(&mock)).unwrap();
        let read = read_pasteboard_payload_with(HarmonyFormFactor::Mobile, Some(&mock)).unwrap();
        assert_eq!(read, payload);
    }

    #[test]
    fn ohos_clipboard_validates_and_denies_image_and_unattached() {
        let mock = MockOhosClipboard::new();
        // Unattached non-OHOS stays honest CapabilityDenied.
        assert!(matches!(
            read_pasteboard_payload_with(HarmonyFormFactor::Mobile, None),
            Err(FormaError::CapabilityDenied { .. })
        ));
        let img = ClipboardPayload {
            plain_text: None,
            html: None,
            image_rgba: Some(ImageBuffer::new(1, 1, vec![255, 0, 0, 255])),
            file_uris: Vec::new(),
        };
        // Bridged image_rgba validates and round-trips losslessly.
        write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &img, Some(&mock)).unwrap();
        assert_eq!(
            read_pasteboard_payload_with(HarmonyFormFactor::Mobile, Some(&mock)).unwrap(),
            img
        );
        // Unattached non-OHOS image write remains honest CapabilityDenied.
        assert!(matches!(
            write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &img, None),
            Err(FormaError::CapabilityDenied { .. })
        ));
        // Oversized image (> MAX_CLIPBOARD_BYTES) rejected even with bridge.
        let huge_img = ClipboardPayload {
            image_rgba: Some(ImageBuffer::new(1025, 1025, vec![0; 1025 * 1025 * 4])),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &huge_img, Some(&mock)),
            Err(FormaError::InvalidOperation { .. })
        ));
        // NUL in plain_text/html and control chars in file_uris + oversized payloads rejected.
        let nul_plain = ClipboardPayload::from_plain_text("bad\0text");
        assert!(matches!(
            write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &nul_plain, Some(&mock)),
            Err(FormaError::InvalidOperation { .. })
        ));
        let nul_html = ClipboardPayload {
            html: Some("<p>\0</p>".to_owned()),
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &nul_html, Some(&mock)),
            Err(FormaError::InvalidOperation { .. })
        ));
        let bad_uri = ClipboardPayload {
            file_uris: vec!["file:///tmp/bad\nuri".to_owned()],
            ..ClipboardPayload::default()
        };
        assert!(matches!(
            write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &bad_uri, Some(&mock)),
            Err(FormaError::InvalidOperation { .. })
        ));
        let huge = ClipboardPayload::from_plain_text("x".repeat(MAX_CLIPBOARD_BYTES + 1));
        assert!(matches!(
            write_pasteboard_payload_with(HarmonyFormFactor::Mobile, &huge, Some(&mock)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn ohos_pasteboard_err_codes_map_permission_honestly() {
        assert!(matches!(
            map_pasteboard_err_code(201, "OH_Pasteboard_GetData"),
            FormaError::CapabilityDenied { .. }
        ));
        assert!(matches!(
            map_pasteboard_err_code(801, "OH_Pasteboard_GetData"),
            FormaError::CapabilityDenied { .. }
        ));
        for rc in [401, 12_900_000, 12_900_003, 12_900_010] {
            assert!(matches!(
                map_pasteboard_err_code(rc, "OH_Pasteboard_GetData"),
                FormaError::InvalidOperation { .. }
            ));
        }
    }

    #[test]
    fn ohos_udmf_collect_records_preserves_coresident_and_512_uris_plus_text_html() {
        // Single record carrying all 3 co-resident representations must not skip HTML/URI.
        let (pt, html, uris) = collect_udmf_records(
            &[0usize],
            MAX_CLIPBOARD_FILE_URIS,
            |_| Ok(Some("plain".to_owned())),
            |_| Ok(Some("<i>html</i>".to_owned())),
            |_| Ok(Some("file://media/one".to_owned())),
        )
        .unwrap();
        assert_eq!(pt.as_deref(), Some("plain"));
        assert_eq!(html.as_deref(), Some("<i>html</i>"));
        assert_eq!(uris, vec!["file://media/one".to_owned()]);

        // 512 separate URI records + 1 plain text + 1 HTML record (514 total) + 1 overflow URI.
        let total = MAX_CLIPBOARD_FILE_URIS + 3;
        let indices: Vec<usize> = (0..total).collect();
        let (pt2, html2, uris2) = collect_udmf_records(
            &indices,
            MAX_CLIPBOARD_FILE_URIS,
            |i| Ok((i == 0).then(|| "t".to_owned())),
            |i| Ok((i == 1).then(|| "<b>h</b>".to_owned())),
            |i| Ok((i >= 2).then(|| format!("file://media/{i}"))),
        )
        .unwrap();
        assert_eq!(pt2.as_deref(), Some("t"));
        assert_eq!(html2.as_deref(), Some("<b>h</b>"));
        assert_eq!(uris2.len(), MAX_CLIPBOARD_FILE_URIS);
        assert_eq!(uris2[0], "file://media/2");
        assert_eq!(
            uris2[MAX_CLIPBOARD_FILE_URIS - 1],
            format!("file://media/{}", MAX_CLIPBOARD_FILE_URIS + 1)
        );
    }

    #[test]
    fn harmonyos_getdata_destroys_nonnull_on_error() {
        use std::cell::Cell;

        struct DropSpy<'a>(&'a Cell<usize>);
        impl Drop for DropSpy<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        // Permission error (201) with non-null guard destroys before returning CapabilityDenied.
        let dropped = Cell::new(0usize);
        let res =
            destroy_udmf_on_err_if_nonnull(201, Some(DropSpy(&dropped)), "OH_Pasteboard_GetData");
        assert!(matches!(res, Err(FormaError::CapabilityDenied { .. })));
        assert_eq!(dropped.get(), 1);

        // Non-permission error with non-null guard destroys before returning InvalidOperation.
        let dropped = Cell::new(0usize);
        let res = destroy_udmf_on_err_if_nonnull(
            12_900_003,
            Some(DropSpy(&dropped)),
            "OH_Pasteboard_GetData",
        );
        assert!(matches!(res, Err(FormaError::InvalidOperation { .. })));
        assert_eq!(dropped.get(), 1);

        // Permission error with null guard maps error without invoking drop.
        let dropped = Cell::new(0usize);
        let res: Result<Option<DropSpy<'_>>, FormaError> =
            destroy_udmf_on_err_if_nonnull(201, None, "OH_Pasteboard_GetData");
        assert!(matches!(res, Err(FormaError::CapabilityDenied { .. })));
        assert_eq!(dropped.get(), 0);

        // Success with null guard returns Ok(None).
        let res: Result<Option<DropSpy<'_>>, FormaError> =
            destroy_udmf_on_err_if_nonnull(0, None, "OH_Pasteboard_GetData");
        assert!(matches!(res, Ok(None)));

        // Success with non-null guard transfers ownership without premature drop.
        let dropped = Cell::new(0usize);
        let guard =
            destroy_udmf_on_err_if_nonnull(0, Some(DropSpy(&dropped)), "OH_Pasteboard_GetData")
                .unwrap();
        assert!(guard.is_some());
        assert_eq!(dropped.get(), 0);
        drop(guard);
        assert_eq!(dropped.get(), 1);
    }
}

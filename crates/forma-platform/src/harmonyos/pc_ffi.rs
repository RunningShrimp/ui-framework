//! HarmonyOS PC `2in1` 原生窗口管理与 UDMF 安全外观层（`SPEC-V4-02-R2`）。
//!
//! 本模块保持 100% 安全 Rust（零 `unsafe`）：
//! - 在 `aarch64-unknown-linux-ohos` 目标上委托 [`crate::harmonyos::ffi`] 中基于
//!   `dlopen`/`dlsym` 懒加载的 `libnative_window_manager.so` 与 `libudmf.so` 绑定，
//!   避免 `COMPAT_API="12"` 下引入 API 13+/15+ 硬 `DT_NEEDED` 依赖；
//! - 在非 OHOS 目标上诚实返回 [`FormaError::CapabilityDenied`]；
//! - `set_window_decor_visible` 在全部目标上诚实返回 `CapabilityDenied`，因
//!   `setWindowDecorVisible` 仅存在于 ArkTS `@ohos.window`，由宿主 `EntryAbility.ets` 调用。

use forma_kernel::FormaError;
use forma_runtime::capability_denied;

use crate::harmonyos::desktop_2in1::UdmfDropPayload;
use crate::harmonyos::stage::HarmonySafeInsets;

/// `OH_WindowManager_*` 扩展标识（懒加载 `libnative_window_manager.so`，API 15+）。
pub const OHOS_WINDOW_MANAGER_EXT: &str = "harmonyos.pc.window_manager";
/// `setWindowDecorVisible` 扩展标识（仅 ArkTS `@ohos.window` 提供）。
pub const OHOS_WINDOW_DECOR_EXT: &str = "harmonyos.pc.window_decor";
/// `OH_UdmfData_*` / `OH_Uds*` 扩展标识（懒加载 `libudmf.so`，核心 API 12+ / FileUri API 13+）。
pub const OHOS_UDMF_EXT: &str = "harmonyos.pc.udmf";
/// `OH_Pasteboard_*` 扩展标识（懒加载 `libpasteboard.so`，`PENDING-HARDWARE-OHOS`）。
pub const OHOS_PASTEBOARD_EXT: &str = "harmonyos.pasteboard";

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

/// 读取 HarmonyOS 剪贴板富载荷（非 OHOS 或缺乏 `libpasteboard.so` 时诚实返回 `CapabilityDenied`）。
///
/// # Errors
/// 目标/符号不可用时返回 [`FormaError::CapabilityDenied`]。
pub fn read_pasteboard_payload(
    _form_factor: crate::harmonyos::framebuffer::HarmonyFormFactor,
) -> Result<forma_kernel::ClipboardPayload, FormaError> {
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        crate::harmonyos::ffi::ohos_read_pasteboard_payload()
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        Err(capability_denied(OHOS_PASTEBOARD_EXT, NON_OHOS_REASON))
    }
}

/// 写入 HarmonyOS 剪贴板富载荷（拒绝不支持的 `html`/`image_rgba` 或缺失 `libpasteboard.so`）。
///
/// # Errors
/// 载荷非法返回 [`FormaError::InvalidOperation`]；
/// 目标/符号/表示不可用返回 [`FormaError::CapabilityDenied`]。
pub fn write_pasteboard_payload(
    _form_factor: crate::harmonyos::framebuffer::HarmonyFormFactor,
    payload: &forma_kernel::ClipboardPayload,
) -> Result<(), FormaError> {
    payload.validate()?;
    if payload.html.is_some() || payload.image_rgba.is_some() {
        return Err(capability_denied(
            OHOS_PASTEBOARD_EXT,
            "OH_UdsHtml/OH_UdsPixelMap symbols pending DevEco API 13+ verification",
        ));
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        crate::harmonyos::ffi::ohos_write_pasteboard_payload(payload)
    }
    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    {
        Err(capability_denied(OHOS_PASTEBOARD_EXT, NON_OHOS_REASON))
    }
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

/// 设置窗口装饰显隐。
///
/// OpenHarmony C NDK `libnative_window_manager.so` 未提供 `setWindowDecorVisible` C 符号；
/// 该能力仅存在于 ArkTS `@ohos.window`，故在全部目标（含 OHOS C-only）上诚实返回
/// [`FormaError::CapabilityDenied`]。
///
/// # Errors
/// 恒返回 [`FormaError::CapabilityDenied`]。
pub fn set_window_decor_visible(_window_id: i32, _visible: bool) -> Result<(), FormaError> {
    Err(capability_denied(
        OHOS_WINDOW_DECOR_EXT,
        "setWindowDecorVisible 仅存在于 ArkTS @ohos.window，请由 EntryAbility.ets 调用",
    ))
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

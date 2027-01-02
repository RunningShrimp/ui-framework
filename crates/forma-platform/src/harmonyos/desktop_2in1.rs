//! PC `2in1` 沉浸式 5 步标题栏守卫与 UDMF 拖拽载荷桥(`SPEC-V3-03-R3`)。
//!
//! 强制顺序:
//! 1. `setWindowDecorVisible(false)` ([`TitlebarStep::DecorHidden`])
//! 2. `setWindowDecorHeight(h)` ([`TitlebarStep::DecorHeightSet`])
//! 3. 上报 `TitlebarAvoidRect` ([`TitlebarStep::AvoidRectReported`])
//! 4. 绑定标题栏拖拽热区 ([`TitlebarStep::DragRegionBound`])
//! 5. 内容顶部应用安全 padding ([`TitlebarStep::SafePaddingApplied`])

use std::collections::BTreeMap;

use forma_kernel::FormaError;
use forma_runtime::{WindowId, capability_denied};

use crate::harmonyos::framebuffer::HarmonyFormFactor;
use crate::harmonyos::pc_ffi::{
    OhosWindowProperties, pc_window_hooks, query_window_avoid_area, query_window_properties,
    set_window_decor_visible, set_window_decor_visible_for_form_factor, udmf_roundtrip_probe,
    validate_udmf_drag_allowed,
};
use crate::harmonyos::stage::{
    HarmonyAvoidArea, HarmonyAvoidAreaType, HarmonySafeInsets, TitlebarAvoidRect,
};

/// 单次 UDMF 拖拽允许携带的最大 URI 数(防止畸形载荷撑爆内存)。
pub const MAX_UDMF_URIS: usize = 256;
/// 单次 UDMF 拖拽允许携带的最大 MIME 数。
pub const MAX_UDMF_MIMES: usize = 64;
/// `window.createWindow` / `destroyWindow` 扩展标识（仅 `Pc2In1` 形态经 ArkTS `@ohos.window` 提供）。
pub const OHOS_PC_MULTI_WINDOW_EXT: &str = "harmonyos.pc.multi_window";
/// 单 Ability 实例允许通过 [`PcMultiWindowManager`] 托管的最大子窗口数。
pub const MAX_PC_WINDOWS: usize = 32;
/// 子窗口名称最大 UTF-8 字节数。
pub const MAX_WINDOW_NAME_LEN: usize = 128;
/// 子窗口标题最大 UTF-8 字节数。
pub const MAX_WINDOW_TITLE_LEN: usize = 256;
/// 子窗口逻辑/像素单边上限（对齐 `forma_xcomponent_napi.cpp` `kMaxSurfaceDim`）。
pub const MAX_PC_WINDOW_DIM: u32 = 8192;

/// PC `2in1` 沉浸式标题栏 5 步状态机步骤。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TitlebarStep {
    /// 步骤 1:隐藏系统默认标题栏装饰(`setWindowDecorVisible(false)`)。
    DecorHidden,
    /// 步骤 2:设置自定义标题栏高度(`setWindowDecorHeight(h)`)。
    DecorHeightSet,
    /// 步骤 3:上报右上角系统控制钮避让矩形。
    AvoidRectReported,
    /// 步骤 4:绑定不与系统控制钮重叠的拖拽热区。
    DragRegionBound,
    /// 步骤 5:向内容区顶部应用安全 padding。
    SafePaddingApplied,
}

/// PC `2in1` 沉浸式 5 步标题栏配置链(乱序、缺步或遮挡系统控制钮一律拒收)。
#[derive(Clone, Debug, PartialEq)]
pub struct ImmersiveTitlebarChain {
    window_width_dp: f32,
    window_height_dp: f32,
    steps: Vec<TitlebarStep>,
    decor_height_dp: Option<f32>,
    control_avoid_rect: Option<TitlebarAvoidRect>,
    drag_region: Option<TitlebarAvoidRect>,
    content_top_padding_dp: Option<f32>,
}

impl ImmersiveTitlebarChain {
    /// 针对给定窗口尺寸(dp)创建新的 5 步配置链。
    ///
    /// # Errors
    /// 窗口宽高非有限或非正时返回 [`FormaError::InvalidOperation`]。
    pub fn new(window_width_dp: f32, window_height_dp: f32) -> Result<Self, FormaError> {
        if !window_width_dp.is_finite()
            || !window_height_dp.is_finite()
            || window_width_dp <= 0.0
            || window_height_dp <= 0.0
        {
            return Err(invalid_desktop(format!(
                "窗口尺寸非法({window_width_dp}x{window_height_dp})"
            )));
        }
        Ok(Self {
            window_width_dp,
            window_height_dp,
            steps: Vec::with_capacity(5),
            decor_height_dp: None,
            control_avoid_rect: None,
            drag_region: None,
            content_top_padding_dp: None,
        })
    }

    /// 步骤 1:`setWindowDecorVisible(false)`。
    ///
    /// # Errors
    /// 重复调用或顺序错误时返回 [`FormaError::InvalidOperation`]。
    pub fn step_hide_window_decor(&mut self) -> Result<(), FormaError> {
        self.expect_step_index(0, TitlebarStep::DecorHidden)?;
        self.steps.push(TitlebarStep::DecorHidden);
        Ok(())
    }

    /// 步骤 1（原生委托）：调用 [`set_window_decor_visible`] 后再推进步骤状态机。
    ///
    /// 若原生调用返回 `CapabilityDenied` 或其它错误，不会推进已完成步骤。
    ///
    /// # Errors
    /// 透传 [`set_window_decor_visible`] 或 [`Self::step_hide_window_decor`] 错误。
    pub fn hide_window_decor_native(&mut self, window_id: i32) -> Result<(), FormaError> {
        set_window_decor_visible(window_id, false)?;
        self.step_hide_window_decor()
    }

    /// 通过原生 `OH_WindowManager_GetWindowProperties` 查询窗口属性（`SPEC-V4-02-R2`）。
    ///
    /// # Errors
    /// 透传 [`query_window_properties`] 错误。
    pub fn query_native_window_properties(
        window_id: i32,
    ) -> Result<OhosWindowProperties, FormaError> {
        query_window_properties(window_id)
    }

    /// 通过原生 `OH_WindowManager_GetWindowAvoidArea` 查询避让区（`SPEC-V4-02-R2`）。
    ///
    /// # Errors
    /// 透传 [`query_window_avoid_area`] 错误。
    pub fn query_native_avoid_area(
        window_id: i32,
        avoid_area_type: i32,
    ) -> Result<HarmonySafeInsets, FormaError> {
        query_window_avoid_area(window_id, avoid_area_type)
    }

    /// 步骤 2:`setWindowDecorHeight(height_dp)`。
    ///
    /// # Errors
    /// 前置步骤缺失、乱序或高度非法时返回 [`FormaError::InvalidOperation`]。
    pub fn step_set_decor_height(&mut self, height_dp: f32) -> Result<(), FormaError> {
        self.expect_step_index(1, TitlebarStep::DecorHeightSet)?;
        if !height_dp.is_finite() || height_dp <= 0.0 || height_dp >= self.window_height_dp {
            return Err(invalid_desktop(format!(
                "标题栏高度非法({height_dp}dp, 窗口高 {}dp)",
                self.window_height_dp
            )));
        }
        self.decor_height_dp = Some(height_dp);
        self.steps.push(TitlebarStep::DecorHeightSet);
        Ok(())
    }

    /// 步骤 3:上报右上角系统控制钮避让矩形。
    ///
    /// # Errors
    /// 前置步骤缺失、矩形越界或未落在标题栏范围内时返回 [`FormaError::InvalidOperation`]。
    pub fn step_report_avoid_rect(&mut self, rect: TitlebarAvoidRect) -> Result<(), FormaError> {
        self.expect_step_index(2, TitlebarStep::AvoidRectReported)?;
        rect.validate()?;
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Err(invalid_desktop("系统控制钮避让矩形宽高必须大于 0"));
        }
        if rect.right() > self.window_width_dp || rect.bottom() > self.window_height_dp {
            return Err(invalid_desktop("系统控制钮避让矩形超出窗口边界"));
        }
        self.control_avoid_rect = Some(rect);
        self.steps.push(TitlebarStep::AvoidRectReported);
        Ok(())
    }

    /// 步骤 4:绑定标题栏拖拽热区(禁止与系统控制钮重叠)。
    ///
    /// # Errors
    /// 前置步骤缺失、矩形越界或与系统控制钮避让区重叠时返回 [`FormaError::InvalidOperation`]。
    pub fn step_bind_drag_region(&mut self, region: TitlebarAvoidRect) -> Result<(), FormaError> {
        self.expect_step_index(3, TitlebarStep::DragRegionBound)?;
        region.validate()?;
        if region.right() > self.window_width_dp || region.bottom() > self.window_height_dp {
            return Err(invalid_desktop("标题栏拖拽热区超出窗口边界"));
        }
        if let Some(control_rect) = self.control_avoid_rect
            && region.intersects(&control_rect)
        {
            return Err(invalid_desktop("标题栏拖拽热区与右上角系统控制钮重叠"));
        }
        self.drag_region = Some(region);
        self.steps.push(TitlebarStep::DragRegionBound);
        Ok(())
    }

    /// 步骤 5:向内容区顶部应用安全 padding(确保内容不遮挡系统控制钮)。
    ///
    /// # Errors
    /// 前置步骤缺失或 padding 小于 `max(decor_height_dp, control_avoid_rect.bottom())` 时报错。
    pub fn step_apply_safe_padding(&mut self, top_padding_dp: f32) -> Result<(), FormaError> {
        self.expect_step_index(4, TitlebarStep::SafePaddingApplied)?;
        if !top_padding_dp.is_finite() || top_padding_dp < 0.0 {
            return Err(invalid_desktop(format!(
                "内容顶部安全 padding 非法({top_padding_dp}dp)"
            )));
        }
        let min_top = self
            .decor_height_dp
            .unwrap_or(0.0)
            .max(self.control_avoid_rect.map_or(0.0, |r| r.bottom()));
        if top_padding_dp < min_top || top_padding_dp >= self.window_height_dp {
            return Err(invalid_desktop(format!(
                "安全 padding({top_padding_dp}dp) 不足以避让系统控制钮(至少 {min_top}dp)"
            )));
        }
        self.content_top_padding_dp = Some(top_padding_dp);
        self.steps.push(TitlebarStep::SafePaddingApplied);
        Ok(())
    }

    /// 5 步配置链是否全部按序完成。
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.steps.len() == 5
    }

    /// 返回已完成步骤副本。
    #[must_use]
    pub fn completed_steps(&self) -> Vec<TitlebarStep> {
        self.steps.clone()
    }

    /// 计算完成 5 步配置后的安全内容矩形(保证与右上角系统控制钮零重叠)。
    ///
    /// # Errors
    /// 任一步骤缺失时返回 [`FormaError::InvalidOperation`]。
    pub fn content_rect(&self) -> Result<TitlebarAvoidRect, FormaError> {
        if !self.is_complete() {
            return Err(invalid_desktop(format!(
                "PC 2in1 沉浸式标题栏配置未完成(已完成 {}/5 步)",
                self.steps.len()
            )));
        }
        let top = self.content_top_padding_dp.unwrap_or(0.0);
        let rect =
            TitlebarAvoidRect::new(0.0, top, self.window_width_dp, self.window_height_dp - top)?;
        self.verify_zero_control_overlap(&rect)?;
        Ok(rect)
    }

    /// 校验候选内容矩形是否与已上报的右上角系统控制钮零重叠。
    ///
    /// # Errors
    /// 未上报避让矩形或存在重叠时返回 [`FormaError::InvalidOperation`]。
    pub fn verify_zero_control_overlap(
        &self,
        content: &TitlebarAvoidRect,
    ) -> Result<(), FormaError> {
        let Some(control_rect) = self.control_avoid_rect else {
            return Err(invalid_desktop("尚未上报系统控制钮避让矩形"));
        };
        if content.intersects(&control_rect) {
            return Err(invalid_desktop("内容矩形与右上角系统控制钮发生重叠"));
        }
        Ok(())
    }

    /// 将完成的 5 步配置写入 [`HarmonyAvoidArea`]。
    ///
    /// # Errors
    /// 5 步未完成时返回 [`FormaError::InvalidOperation`]。
    pub fn apply_to_avoid_area(&self, avoid_area: &mut HarmonyAvoidArea) -> Result<(), FormaError> {
        let _ = self.content_rect()?;
        let top = self.content_top_padding_dp.unwrap_or(0.0);
        avoid_area.set_area(
            HarmonyAvoidAreaType::Titlebar,
            HarmonySafeInsets {
                top,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            },
        )?;
        if let Some(control_rect) = self.control_avoid_rect {
            avoid_area.set_titlebar_avoid_rect(control_rect)?;
        }
        Ok(())
    }

    fn expect_step_index(&self, expected: usize, step: TitlebarStep) -> Result<(), FormaError> {
        if self.steps.len() != expected {
            return Err(invalid_desktop(format!(
                "沉浸式标题栏步骤乱序:期望第 {} 步({step:?}),当前已完成 {} 步",
                expected + 1,
                self.steps.len()
            )));
        }
        Ok(())
    }
}

/// HarmonyOS UDMF 拖拽投递载荷(`SPEC-V3-03-R3`)。
#[derive(Clone, Debug, PartialEq)]
pub struct UdmfDropPayload {
    /// 载荷 MIME 类型列表。
    pub mime_types: Vec<String>,
    /// 可选纯文本内容。
    pub text: Option<String>,
    /// 可选文件/资源 URI 列表。
    pub uri_list: Vec<String>,
    /// 落点逻辑坐标 `(x, y)`。
    pub point: (f32, f32),
}

/// 供引擎消费的标准化拖拽投递事件(`EngineInput::DragDrop` 适配器 DTO)。
#[derive(Clone, Debug, PartialEq)]
pub struct HarmonyDragDropEvent {
    /// 已校验的 MIME 类型列表。
    pub mime_types: Vec<String>,
    /// 可选纯文本内容。
    pub text: Option<String>,
    /// 已校验的 URI 列表。
    pub uri_list: Vec<String>,
    /// 落点 X(逻辑 dp)。
    pub x: f32,
    /// 落点 Y(逻辑 dp)。
    pub y: f32,
}

impl UdmfDropPayload {
    /// 校验坐标、集合上限与非空载荷。
    ///
    /// # Errors
    /// 非有限坐标、超限数量或空载荷时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        if !self.point.0.is_finite() || !self.point.1.is_finite() {
            return Err(invalid_desktop("UDMF 拖拽坐标含非有限浮点值"));
        }
        if self.mime_types.len() > MAX_UDMF_MIMES {
            return Err(invalid_desktop(format!(
                "UDMF mime_types 超出上限 {MAX_UDMF_MIMES}"
            )));
        }
        if self.uri_list.len() > MAX_UDMF_URIS {
            return Err(invalid_desktop(format!(
                "UDMF uri_list 超出上限 {MAX_UDMF_URIS}"
            )));
        }
        if self.text.is_none() && self.uri_list.is_empty() && self.mime_types.is_empty() {
            return Err(invalid_desktop("UDMF 拖拽载荷不可为空"));
        }
        if self
            .uri_list
            .iter()
            .any(|uri| uri.trim().is_empty() || uri.chars().any(char::is_control))
        {
            return Err(invalid_desktop("UDMF URI 含空项或控制字符"));
        }
        Ok(())
    }

    /// 通过原生 UDMF (`libudmf.so`) 往返校验载荷（`SPEC-V4-02-R2`）。
    ///
    /// # Errors
    /// 透传 [`udmf_roundtrip_probe`] 错误。
    pub fn roundtrip_via_native_udmf(&self) -> Result<Self, FormaError> {
        udmf_roundtrip_probe(self)
    }

    /// 校验并转换为标准化 [`HarmonyDragDropEvent`]。
    ///
    /// # Errors
    /// 透传 [`Self::validate`] 校验错误。
    pub fn into_drag_drop_event(self) -> Result<HarmonyDragDropEvent, FormaError> {
        self.validate()?;
        Ok(HarmonyDragDropEvent {
            mime_types: self.mime_types,
            text: self.text,
            uri_list: self.uri_list,
            x: self.point.0,
            y: self.point.1,
        })
    }

    /// 校验并转换为全平台统一的 [`forma_kernel::DragDropEvent::Drop`]（`SPEC-V4-04-R2`）。
    ///
    /// # Errors
    /// 坐标非有限或 `ClipboardPayload::validate` 失败时返回 [`FormaError::InvalidOperation`]。
    pub fn into_unified_drop(self) -> Result<forma_kernel::DragDropEvent, FormaError> {
        if !self.point.0.is_finite() || !self.point.1.is_finite() {
            return Err(invalid_desktop("UDMF 拖拽坐标含非有限浮点值"));
        }
        let payload = forma_kernel::ClipboardPayload {
            plain_text: self.text,
            file_uris: self.uri_list,
            ..forma_kernel::ClipboardPayload::default()
        };
        payload.validate()?;
        Ok(forma_kernel::DragDropEvent::Drop(
            payload,
            self.point.0,
            self.point.1,
        ))
    }

    /// 按设备形态校验并转换为 [`HarmonyDragDropEvent`]（`Mobile` 拒绝）。
    ///
    /// # Errors
    /// `Mobile` 返回 [`FormaError::CapabilityDenied`]；载荷非法返回 [`FormaError::InvalidOperation`]。
    pub fn into_drag_drop_event_for(
        self,
        form_factor: HarmonyFormFactor,
    ) -> Result<HarmonyDragDropEvent, FormaError> {
        validate_udmf_drag_allowed(form_factor)?;
        self.into_drag_drop_event()
    }

    /// 按设备形态校验并转换为统一 [`forma_kernel::DragDropEvent::Drop`]（`Mobile` 拒绝）。
    ///
    /// 校验细微差异：本方法委托 [`Self::into_unified_drop`]，校验有限坐标及
    /// [`forma_kernel::ClipboardPayload::validate`]（文本/HTML/图片/URI 上限与控制字符），
    /// 不会调用 [`Self::validate`]（因此不限制 `MAX_UDMF_MIMES` 或拒绝仅含 `mime_types` 的载荷）。
    ///
    /// # Errors
    /// `Mobile` 返回 [`FormaError::CapabilityDenied`]；载荷非法返回 [`FormaError::InvalidOperation`]。
    pub fn into_unified_drop_for(
        self,
        form_factor: HarmonyFormFactor,
    ) -> Result<forma_kernel::DragDropEvent, FormaError> {
        validate_udmf_drag_allowed(form_factor)?;
        self.into_unified_drop()
    }
}

/// Stage 模型允许 `window.createWindow` 创建的子窗口类型（对齐 `@ohos.window.d.ts` `WindowType`）。
///
/// 刻意排除 `TYPE_APP`（`FAModelOnly`）、`TYPE_SYSTEM_ALERT`（已废弃）与 `TYPE_MAIN`（API 18+ 禁用于创建）。
///
/// 注意：HarmonyOS SDK 文档中两个 `window.createWindow` 重载均标注
/// `@permission ohos.permission.SYSTEM_FLOAT_WINDOW [since 12]`
/// （`@ohos.window.d.ts:1921-1925,1954-1958`），并非仅 [`Self::Float`]；
/// 无该权限下 [`Self::Dialog`] 是否触发 `BusinessError 201` 仍待真机/模拟器验证
/// （`PENDING-HARDWARE-OHOS`）。
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OhosChildWindowType {
    /// 全局悬浮窗（`TYPE_FLOAT = 8`）。
    Float = 8,
    /// 对话框/模态子窗（`TYPE_DIALOG = 16`，支持 `parentId`/`decorEnabled`/`title`）。
    Dialog = 16,
}

/// `HarmonyOS-PC` `window.createWindow` 配置快照（镜像 `@ohos.window.Configuration`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OhosCreateWindowConfig {
    /// 窗口唯一标识名（非空、无首尾空白与控制字符、`<= MAX_WINDOW_NAME_LEN`）。
    pub name: String,
    /// Stage 模型窗口类型（默认为 [`OhosChildWindowType::Dialog`]）。
    pub window_type: OhosChildWindowType,
    /// 可选父窗口 OS ID（对齐 `OhosWindowProperties::window_id`）。
    pub parent_id: Option<u32>,
    /// 可选目标屏幕 ID（对齐 `OhosWindowProperties::display_id`）。
    pub display_id: Option<u32>,
    /// 是否启用系统窗口装饰（仅 `Dialog` 允许 `true`，对齐 `@ohos.window.d.ts:1459`）。
    pub decor_enabled: bool,
    /// 可选窗口标题（无控制字符、`<= MAX_WINDOW_TITLE_LEN`）。
    ///
    /// 注意：对齐 `@ohos.window.d.ts:1466-1472`，当 `decor_enabled == false` 时系统忽略 `title`。
    pub title: Option<String>,
    /// 初始宽度（px，`1..=MAX_PC_WINDOW_DIM`）。
    pub width_px: u32,
    /// 初始高度（px，`1..=MAX_PC_WINDOW_DIM`）。
    pub height_px: u32,
}

impl OhosCreateWindowConfig {
    /// 构造默认无装饰 `TYPE_DIALOG` PC 子窗配置。
    #[must_use]
    pub fn dialog(name: impl Into<String>, width_px: u32, height_px: u32) -> Self {
        Self {
            name: name.into(),
            window_type: OhosChildWindowType::Dialog,
            parent_id: None,
            display_id: None,
            decor_enabled: false,
            title: None,
            width_px,
            height_px,
        }
    }

    /// 校验窗口名、尺寸、标题与 `decor_enabled` 类型约束。
    ///
    /// # Errors
    /// 任意字段越界、含控制字符或对非 `Dialog` 启用 `decor_enabled` 时返回
    /// [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        let trimmed = self.name.trim();
        if trimmed.is_empty()
            || self.name != trimmed
            || self.name.len() > MAX_WINDOW_NAME_LEN
            || self.name.chars().any(char::is_control)
        {
            return Err(invalid_desktop(
                "PC 子窗名称非法（不可为空、含首尾空白、控制字符或超出 MAX_WINDOW_NAME_LEN）",
            ));
        }
        if self.width_px == 0
            || self.height_px == 0
            || self.width_px > MAX_PC_WINDOW_DIM
            || self.height_px > MAX_PC_WINDOW_DIM
        {
            return Err(invalid_desktop(format!(
                "PC 子窗尺寸越界({}x{}, 允许 1..={MAX_PC_WINDOW_DIM})",
                self.width_px, self.height_px
            )));
        }
        if let Some(title) = &self.title
            && (title.len() > MAX_WINDOW_TITLE_LEN || title.chars().any(char::is_control))
        {
            return Err(invalid_desktop(
                "PC 子窗标题非法（不可含控制字符或超出 MAX_WINDOW_TITLE_LEN）",
            ));
        }
        if self.decor_enabled && self.window_type != OhosChildWindowType::Dialog {
            return Err(invalid_desktop(
                "decor_enabled 仅支持 OhosChildWindowType::Dialog（对齐 @ohos.window.d.ts:1459）",
            ));
        }
        Ok(())
    }
}

/// 校验当前设备形态是否允许 PC 多窗口创建/销毁（仅 `Pc2In1` 允许，`Mobile` 显式拒绝）。
///
/// # Errors
/// 非 `Pc2In1` 形态返回 [`FormaError::CapabilityDenied`]（`extension = OHOS_PC_MULTI_WINDOW_EXT`）。
pub fn validate_multi_window_allowed(form_factor: HarmonyFormFactor) -> Result<(), FormaError> {
    if form_factor != HarmonyFormFactor::Pc2In1 {
        return Err(capability_denied(
            OHOS_PC_MULTI_WINDOW_EXT,
            "window.createWindow multi-window is only supported on HarmonyOS PC 2in1",
        ));
    }
    Ok(())
}

/// 已登记 PC 子窗的只读值快照（扁平拥有型，无借用生命周期）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OhosPcWindowRecord {
    /// 壳层内唯一子窗句柄（主窗由外部管理，子窗自 `WindowId(1)` 递增分配）。
    pub id: WindowId,
    /// 创建时通过校验的窗口配置。
    pub config: OhosCreateWindowConfig,
}

/// `HarmonyOS-PC` 多窗口生命周期注册表与 `Mobile` 形态拒绝守卫（`SPEC-V5-02-R4`）。
#[derive(Clone, Debug)]
pub struct PcMultiWindowManager {
    form_factor: HarmonyFormFactor,
    next_id: u64,
    windows: BTreeMap<WindowId, OhosCreateWindowConfig>,
}

impl PcMultiWindowManager {
    /// 按给定设备形态创建管理器（`Mobile` 形态下所有变更接口均返回 `CapabilityDenied`）。
    #[must_use]
    pub fn new(form_factor: HarmonyFormFactor) -> Self {
        Self {
            form_factor,
            next_id: 1,
            windows: BTreeMap::new(),
        }
    }

    /// 返回当前设备形态。
    #[must_use]
    pub const fn form_factor(&self) -> HarmonyFormFactor {
        self.form_factor
    }

    /// 返回当前存活的子窗数量。
    #[must_use]
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    /// 返回存活子窗句柄列表（按 `WindowId` 升序）。
    #[must_use]
    pub fn window_ids(&self) -> Vec<WindowId> {
        self.windows.keys().copied().collect()
    }

    /// 查询指定子窗的值快照副本。
    #[must_use]
    pub fn get_window(&self, id: WindowId) -> Option<OhosPcWindowRecord> {
        self.windows
            .get(&id)
            .cloned()
            .map(|config| OhosPcWindowRecord { id, config })
    }

    /// 在 `Pc2In1` 形态下校验配置、查重/限额，并通过宿主闭包调用 `window.createWindow` 后登记句柄。
    ///
    /// 若形态拒收、校验失败、超限、重名、`WindowId` 溢出或 `host_create` 返回错误，状态保持完全不变。
    ///
    /// # Errors
    /// - `Mobile` 形态返回 [`FormaError::CapabilityDenied`]；
    /// - 配置非法、重名、达到 [`MAX_PC_WINDOWS`] 或 `next_id` 溢出返回 [`FormaError::InvalidOperation`]；
    /// - 宿主创建失败透传 `host_create` 错误。
    pub fn create_window(
        &mut self,
        config: OhosCreateWindowConfig,
        host_create: impl FnOnce(&OhosCreateWindowConfig) -> Result<(), FormaError>,
    ) -> Result<WindowId, FormaError> {
        validate_multi_window_allowed(self.form_factor)?;
        config.validate()?;
        if self.windows.len() >= MAX_PC_WINDOWS {
            return Err(invalid_desktop(format!(
                "PC 子窗数量已达上限 {MAX_PC_WINDOWS}"
            )));
        }
        if self.windows.values().any(|w| w.name == config.name) {
            return Err(invalid_desktop(format!("PC 子窗名称重复: {}", config.name)));
        }
        let next = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| invalid_desktop("PC 子窗 WindowId 溢出"))?;
        host_create(&config)?;
        let id = WindowId(self.next_id);
        self.next_id = next;
        self.windows.insert(id, config);
        Ok(id)
    }

    /// 原生委托：在 `Pc2In1` 形态下若已通过 [`crate::harmonyos::pc_ffi::register_pc_window_hooks`]
    /// 注册回调则走真实 `window.createWindow` 路径并登记返回的窗口 ID；未注册或 `Mobile` 形态诚实返回
    /// [`FormaError::CapabilityDenied`]。
    ///
    /// # Errors
    /// - `Mobile` 形态或未注册回调返回 [`FormaError::CapabilityDenied`]；
    /// - 配置非法、重名、达到 [`MAX_PC_WINDOWS`]、返回 ID 为 `0`/重复返回 [`FormaError::InvalidOperation`]；
    /// - 回调失败透传错误且不修改注册表。
    pub fn create_window_native(
        &mut self,
        config: OhosCreateWindowConfig,
    ) -> Result<WindowId, FormaError> {
        validate_multi_window_allowed(self.form_factor)?;
        config.validate()?;
        if self.windows.len() >= MAX_PC_WINDOWS {
            return Err(invalid_desktop(format!(
                "PC 子窗数量已达上限 {MAX_PC_WINDOWS}"
            )));
        }
        if self.windows.values().any(|w| w.name == config.name) {
            return Err(invalid_desktop(format!("PC 子窗名称重复: {}", config.name)));
        }
        let Some(hooks) = pc_window_hooks() else {
            return Err(capability_denied(
                OHOS_PC_MULTI_WINDOW_EXT,
                "window.createWindow 原生回调未注册，请经 EntryAbility.ets 注册或调用",
            ));
        };
        let raw_id = hooks.create_window(&config)?;
        if raw_id == 0 {
            return Err(invalid_desktop("PC 原生 create_window 返回无效窗口 ID 0"));
        }
        let id = WindowId(raw_id);
        if self.windows.contains_key(&id) {
            return Err(invalid_desktop(format!("PC 原生窗口 ID 重复: {raw_id}")));
        }
        if let Some(next) = raw_id.checked_add(1) {
            self.next_id = self.next_id.max(next);
        }
        self.windows.insert(id, config);
        Ok(id)
    }

    /// 原生委托：在 `Pc2In1` 形态下通过已注册回调销毁子窗（失败保留记录避免泄漏句柄）。
    ///
    /// # Errors
    /// - `Mobile` 形态或未注册回调返回 [`FormaError::CapabilityDenied`]；
    /// - 句柄不存在返回 [`FormaError::InvalidOperation`]；
    /// - 回调失败透传错误。
    pub fn close_window_native(&mut self, id: WindowId) -> Result<(), FormaError> {
        validate_multi_window_allowed(self.form_factor)?;
        let name = self
            .windows
            .get(&id)
            .map(|cfg| cfg.name.clone())
            .ok_or_else(|| invalid_desktop(format!("PC 子窗不存在或已关闭: {id:?}")))?;
        let Some(hooks) = pc_window_hooks() else {
            return Err(capability_denied(
                OHOS_PC_MULTI_WINDOW_EXT,
                "destroyWindow 原生回调未注册，请经 EntryAbility.ets 注册或调用",
            ));
        };
        hooks.destroy_window(id.0, &name)?;
        self.windows.remove(&id);
        Ok(())
    }

    /// 原生委托：按当前设备形态设置窗口装饰显隐（`Mobile` 形态即使已注册回调也显式拒绝）。
    ///
    /// # Errors
    /// - `Mobile` 形态或未注册回调返回 [`FormaError::CapabilityDenied`]；
    /// - 回调失败透传错误。
    pub fn set_window_decor_visible(
        &self,
        window_id: i32,
        visible: bool,
    ) -> Result<(), FormaError> {
        set_window_decor_visible_for_form_factor(self.form_factor, window_id, visible)
    }

    /// 在 `Pc2In1` 形态下经宿主闭包调用 `destroyWindow()` 后注销句柄。
    ///
    /// 若 `host_destroy` 失败，保留登记项避免静默泄漏句柄。
    ///
    /// # Errors
    /// - `Mobile` 形态返回 [`FormaError::CapabilityDenied`]；
    /// - 句柄不存在或已关闭返回 [`FormaError::InvalidOperation`]；
    /// - 宿主销毁失败透传 `host_destroy` 错误。
    pub fn close_window(
        &mut self,
        id: WindowId,
        host_destroy: impl FnOnce(&str) -> Result<(), FormaError>,
    ) -> Result<(), FormaError> {
        validate_multi_window_allowed(self.form_factor)?;
        let name = self
            .windows
            .get(&id)
            .map(|cfg| cfg.name.clone())
            .ok_or_else(|| invalid_desktop(format!("PC 子窗不存在或已关闭: {id:?}")))?;
        host_destroy(&name)?;
        self.windows.remove(&id);
        Ok(())
    }

    /// 尝试销毁全部存活子窗（供 `onWindowStageDestroy` 对齐）；仅移除销毁成功的条目，
    /// 全部成功返回 `Ok(closed_count)`，存在失败时返回首个错误（仍继续尝试销毁其余窗口）。
    ///
    /// # Errors
    /// - `Mobile` 形态返回 [`FormaError::CapabilityDenied`]；
    /// - 任一窗口销毁失败返回首个宿主错误。
    pub fn close_all(
        &mut self,
        mut host_destroy: impl FnMut(&str) -> Result<(), FormaError>,
    ) -> Result<usize, FormaError> {
        validate_multi_window_allowed(self.form_factor)?;
        let entries: Vec<(WindowId, String)> = self
            .windows
            .iter()
            .map(|(id, cfg)| (*id, cfg.name.clone()))
            .collect();
        let mut closed = 0usize;
        let mut first_err: Option<FormaError> = None;
        for (id, name) in entries {
            match host_destroy(&name) {
                Ok(()) => {
                    self.windows.remove(&id);
                    closed += 1;
                }
                Err(err) => {
                    first_err.get_or_insert(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(closed),
        }
    }
}

fn invalid_desktop(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn titlebar_chain_rejects_out_of_order_and_protects_control_buttons() {
        for (width, height) in [(1920.0, 1080.0), (2560.0, 1600.0)] {
            let mut chain = ImmersiveTitlebarChain::new(width, height).unwrap();
            let control_rect = TitlebarAvoidRect::new(width - 138.0, 0.0, 138.0, 40.0).unwrap();

            // Calling step 2 before step 1 must fail.
            assert!(chain.step_set_decor_height(40.0).is_err());
            assert!(chain.content_rect().is_err());

            chain.step_hide_window_decor().unwrap();
            // Calling step 3 before step 2 must fail.
            assert!(chain.step_report_avoid_rect(control_rect).is_err());

            chain.step_set_decor_height(40.0).unwrap();
            chain.step_report_avoid_rect(control_rect).unwrap();

            // Drag region overlapping top-right window controls must fail.
            let overlapping_drag = TitlebarAvoidRect::new(0.0, 0.0, width, 40.0).unwrap();
            assert!(chain.step_bind_drag_region(overlapping_drag).is_err());

            let safe_drag = TitlebarAvoidRect::new(0.0, 0.0, width - 138.0, 40.0).unwrap();
            chain.step_bind_drag_region(safe_drag).unwrap();

            // Insufficient top padding must fail.
            assert!(chain.step_apply_safe_padding(24.0).is_err());
            chain.step_apply_safe_padding(40.0).unwrap();

            assert!(chain.is_complete());
            let content = chain.content_rect().unwrap();
            assert!(!content.intersects(&control_rect));
            assert_eq!(content.y, 40.0);

            let mut avoid_area = HarmonyAvoidArea::new();
            chain.apply_to_avoid_area(&mut avoid_area).unwrap();
            assert_eq!(avoid_area.merged_insets().top, 40.0);
            assert_eq!(avoid_area.titlebar_avoid_rect(), Some(control_rect));
        }
    }

    #[test]
    fn udmf_drop_converts_to_engine_drag_drop() {
        let payload = UdmfDropPayload {
            mime_types: vec!["text/plain".to_owned(), "text/uri-list".to_owned()],
            text: Some("hello harmony".to_owned()),
            uri_list: vec!["file:///tmp/demo.png".to_owned()],
            point: (320.0, 180.0),
        };
        let event = payload.into_drag_drop_event().unwrap();
        assert_eq!(event.x, 320.0);
        assert_eq!(event.y, 180.0);
        assert_eq!(event.text.as_deref(), Some("hello harmony"));
        assert_eq!(event.uri_list, vec!["file:///tmp/demo.png".to_owned()]);

        let bad_coord = UdmfDropPayload {
            mime_types: vec!["text/plain".to_owned()],
            text: Some("x".to_owned()),
            uri_list: Vec::new(),
            point: (f32::NAN, 1.0),
        };
        assert!(bad_coord.into_drag_drop_event().is_err());

        let empty = UdmfDropPayload {
            mime_types: Vec::new(),
            text: None,
            uri_list: Vec::new(),
            point: (0.0, 0.0),
        };
        assert!(empty.into_drag_drop_event().is_err());
    }

    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    #[test]
    fn desktop_native_ffi_returns_capability_denied_off_ohos() {
        let _hook_lock = crate::harmonyos::pc_ffi::lock_pc_window_hooks_for_test();
        let mut chain = ImmersiveTitlebarChain::new(1920.0, 1080.0).unwrap();
        assert!(matches!(
            chain.hide_window_decor_native(1),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(chain.completed_steps().is_empty());

        assert!(matches!(
            ImmersiveTitlebarChain::query_native_window_properties(1),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            ImmersiveTitlebarChain::query_native_avoid_area(1, 0),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let payload = UdmfDropPayload {
            mime_types: vec!["text/plain".to_owned()],
            text: Some("hello".to_owned()),
            uri_list: Vec::new(),
            point: (10.0, 20.0),
        };
        assert!(matches!(
            payload.roundtrip_via_native_udmf(),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn pc_multi_window_creates_lists_and_closes_windows_atomically() {
        let _hook_lock = crate::harmonyos::pc_ffi::lock_pc_window_hooks_for_test();
        let mut manager = PcMultiWindowManager::new(HarmonyFormFactor::Pc2In1);
        assert_eq!(manager.form_factor(), HarmonyFormFactor::Pc2In1);
        assert_eq!(manager.window_count(), 0);
        assert!(manager.window_ids().is_empty());

        let mut inspector = OhosCreateWindowConfig::dialog("inspector", 480, 640);
        inspector.parent_id = Some(1);
        inspector.display_id = Some(0);
        inspector.decor_enabled = true;
        inspector.title = Some("Inspector".to_owned());

        let id1 = manager
            .create_window(inspector.clone(), |_| Ok(()))
            .unwrap();
        let id2 = manager
            .create_window(OhosCreateWindowConfig::dialog("palette", 320, 480), |_| {
                Ok(())
            })
            .unwrap();
        assert_eq!(id1, WindowId(1));
        assert_eq!(id2, WindowId(2));
        assert_eq!(manager.window_count(), 2);
        assert_eq!(manager.window_ids(), vec![id1, id2]);
        let record1 = manager.get_window(id1).unwrap();
        assert_eq!(record1.id, id1);
        assert_eq!(record1.config, inspector);

        // Host create failure must not mutate window table or consume next WindowId.
        let err = manager
            .create_window(OhosCreateWindowConfig::dialog("broken", 400, 300), |_| {
                Err(invalid_desktop("simulated createWindow failure"))
            })
            .unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
        assert_eq!(manager.window_count(), 2);
        let id3 = manager
            .create_window(
                OhosCreateWindowConfig::dialog("recovered", 400, 300),
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(id3, WindowId(3));

        // Non-ArkTS Rust path must honestly deny window.createWindow even on Pc2In1.
        assert!(matches!(
            manager.create_window_native(OhosCreateWindowConfig::dialog("native", 400, 300)),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));
        assert_eq!(manager.window_count(), 3);

        // Invalid configs and duplicates must fail before calling host_create.
        let mut float_with_decor = OhosCreateWindowConfig::dialog("float_decor", 300, 200);
        float_with_decor.window_type = OhosChildWindowType::Float;
        float_with_decor.decor_enabled = true;

        let mut bad_title_len = OhosCreateWindowConfig::dialog("title_len", 300, 200);
        bad_title_len.title = Some("t".repeat(MAX_WINDOW_TITLE_LEN + 1));

        let mut bad_title_ctrl = OhosCreateWindowConfig::dialog("title_ctrl", 300, 200);
        bad_title_ctrl.title = Some("bad\0title".to_owned());

        let invalid_configs = vec![
            OhosCreateWindowConfig::dialog("inspector", 300, 200),
            OhosCreateWindowConfig::dialog(" padded ", 300, 200),
            OhosCreateWindowConfig::dialog("", 300, 200),
            OhosCreateWindowConfig::dialog("   ", 300, 200),
            OhosCreateWindowConfig::dialog("bad\nname", 300, 200),
            OhosCreateWindowConfig::dialog("a".repeat(MAX_WINDOW_NAME_LEN + 1), 300, 200),
            OhosCreateWindowConfig::dialog("zero_w", 0, 200),
            OhosCreateWindowConfig::dialog("zero_h", 200, 0),
            OhosCreateWindowConfig::dialog("huge_w", MAX_PC_WINDOW_DIM + 1, 200),
            OhosCreateWindowConfig::dialog("huge_h", 200, MAX_PC_WINDOW_DIM + 1),
            bad_title_len,
            bad_title_ctrl,
            float_with_decor,
        ];
        for cfg in invalid_configs {
            let mut host_called = false;
            let res = manager.create_window(cfg, |_| {
                host_called = true;
                Ok(())
            });
            assert!(matches!(res, Err(FormaError::InvalidOperation { .. })));
            assert!(!host_called);
        }

        // Fill up to MAX_PC_WINDOWS, then verify MAX_PC_WINDOWS + 1 is rejected.
        for idx in manager.window_count()..MAX_PC_WINDOWS {
            let _ = manager
                .create_window(
                    OhosCreateWindowConfig::dialog(format!("child_{idx}"), 200, 150),
                    |_| Ok(()),
                )
                .unwrap();
        }
        assert_eq!(manager.window_count(), MAX_PC_WINDOWS);
        let mut overflow_called = false;
        let overflow =
            manager.create_window(OhosCreateWindowConfig::dialog("overflow", 200, 150), |_| {
                overflow_called = true;
                Ok(())
            });
        assert!(matches!(overflow, Err(FormaError::InvalidOperation { .. })));
        assert!(!overflow_called);

        // Host close failure must retain the record.
        let close_err = manager
            .close_window(id1, |_| Err(invalid_desktop("destroyWindow failed")))
            .unwrap_err();
        assert!(matches!(close_err, FormaError::InvalidOperation { .. }));
        assert!(manager.get_window(id1).is_some());

        // Successful close removes record; double-close and unknown id fail without host call.
        let mut closed_name = String::new();
        manager
            .close_window(id1, |name| {
                closed_name = name.to_owned();
                Ok(())
            })
            .unwrap();
        assert_eq!(closed_name, "inspector");
        assert!(manager.get_window(id1).is_none());

        for missing_id in [id1, WindowId(999)] {
            let mut destroy_called = false;
            let res = manager.close_window(missing_id, |_| {
                destroy_called = true;
                Ok(())
            });
            assert!(matches!(res, Err(FormaError::InvalidOperation { .. })));
            assert!(!destroy_called);
        }

        // Partial close_all failure must attempt all remaining windows, keep only failures, and return first error.
        let expected_remaining = manager.window_count();
        let mut attempted = Vec::new();
        let partial = manager.close_all(|name| {
            attempted.push(name.to_owned());
            if name == "palette" {
                Err(invalid_desktop("sticky palette"))
            } else {
                Ok(())
            }
        });
        assert!(matches!(partial, Err(FormaError::InvalidOperation { .. })));
        assert_eq!(attempted.len(), expected_remaining);
        assert_eq!(manager.window_count(), 1);
        assert_eq!(
            manager.get_window(id2).map(|r| r.config.name),
            Some("palette".to_owned())
        );

        let closed = manager.close_all(|_| Ok(())).unwrap();
        assert_eq!(closed, 1);
        assert_eq!(manager.window_count(), 0);
    }

    #[test]
    fn mobile_rejects_pc_multi_window_and_udmf_cleanly() {
        assert!(validate_multi_window_allowed(HarmonyFormFactor::Pc2In1).is_ok());
        assert!(matches!(
            validate_multi_window_allowed(HarmonyFormFactor::Mobile),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));

        let mut manager = PcMultiWindowManager::new(HarmonyFormFactor::Mobile);
        assert_eq!(manager.form_factor(), HarmonyFormFactor::Mobile);

        let mut create_called = false;
        assert!(matches!(
            manager.create_window(OhosCreateWindowConfig::dialog("sub", 320, 240), |_| {
                create_called = true;
                Ok(())
            }),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));
        assert!(!create_called);

        assert!(matches!(
            manager.create_window_native(OhosCreateWindowConfig::dialog("sub", 320, 240)),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));

        let mut close_called = false;
        assert!(matches!(
            manager.close_window(WindowId(1), |_| {
                close_called = true;
                Ok(())
            }),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));
        assert!(!close_called);

        let mut close_all_called = false;
        assert!(matches!(
            manager.close_all(|_| {
                close_all_called = true;
                Ok(())
            }),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));
        assert!(!close_all_called);

        let payload = UdmfDropPayload {
            mime_types: vec!["text/plain".to_owned()],
            text: Some("hello".to_owned()),
            uri_list: Vec::new(),
            point: (12.0, 24.0),
        };
        assert!(matches!(
            payload.clone().into_drag_drop_event_for(HarmonyFormFactor::Mobile),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == "harmonyos.pc.udmf"
        ));
        assert!(matches!(
            payload.clone().into_unified_drop_for(HarmonyFormFactor::Mobile),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == "harmonyos.pc.udmf"
        ));
        assert!(
            payload
                .clone()
                .into_drag_drop_event_for(HarmonyFormFactor::Pc2In1)
                .is_ok()
        );
        assert!(matches!(
            payload.into_unified_drop_for(HarmonyFormFactor::Pc2In1),
            Ok(forma_kernel::DragDropEvent::Drop(_, 12.0, 24.0))
        ));
    }

    #[test]
    fn pc_create_window_and_decor_visible_route_through_registered_hooks() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Mutex};

        use crate::harmonyos::pc_ffi::{
            OHOS_WINDOW_DECOR_EXT, OhosPcWindowHooks, clear_pc_window_hooks,
            lock_pc_window_hooks_for_test, register_pc_window_hooks, set_window_decor_visible,
            set_window_decor_visible_for_form_factor,
        };

        struct RecordingPcHooks {
            next_id: AtomicU64,
            created: Mutex<Vec<(u64, String)>>,
            destroyed: Mutex<Vec<(u64, String)>>,
            decor_calls: Mutex<Vec<(i32, bool)>>,
            fail_create: Mutex<bool>,
            fail_destroy: Mutex<bool>,
        }

        impl OhosPcWindowHooks for RecordingPcHooks {
            fn create_window(&self, config: &OhosCreateWindowConfig) -> Result<u64, FormaError> {
                if *self.fail_create.lock().unwrap() {
                    return Err(invalid_desktop("hook create failure"));
                }
                let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                self.created.lock().unwrap().push((id, config.name.clone()));
                Ok(id)
            }

            fn destroy_window(&self, window_id: u64, name: &str) -> Result<(), FormaError> {
                if *self.fail_destroy.lock().unwrap() {
                    return Err(invalid_desktop("hook destroy failure"));
                }
                self.destroyed
                    .lock()
                    .unwrap()
                    .push((window_id, name.to_owned()));
                Ok(())
            }

            fn set_window_decor_visible(
                &self,
                window_id: i32,
                visible: bool,
            ) -> Result<(), FormaError> {
                self.decor_calls.lock().unwrap().push((window_id, visible));
                Ok(())
            }
        }

        struct ClearHooksGuard;
        impl Drop for ClearHooksGuard {
            fn drop(&mut self) {
                clear_pc_window_hooks();
            }
        }

        let _lock = lock_pc_window_hooks_for_test();
        let _guard = ClearHooksGuard;
        clear_pc_window_hooks();

        let mut manager = PcMultiWindowManager::new(HarmonyFormFactor::Pc2In1);
        assert!(matches!(
            manager.create_window_native(OhosCreateWindowConfig::dialog("unhooked", 320, 240)),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));
        assert!(matches!(
            set_window_decor_visible(1, false),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_WINDOW_DECOR_EXT
        ));

        let hooks = Arc::new(RecordingPcHooks {
            next_id: AtomicU64::new(100),
            created: Mutex::new(Vec::new()),
            destroyed: Mutex::new(Vec::new()),
            decor_calls: Mutex::new(Vec::new()),
            fail_create: Mutex::new(false),
            fail_destroy: Mutex::new(false),
        });
        register_pc_window_hooks(hooks.clone());

        let id1 = manager
            .create_window_native(OhosCreateWindowConfig::dialog("win_a", 640, 480))
            .unwrap();
        let id2 = manager
            .create_window_native(OhosCreateWindowConfig::dialog("win_b", 500, 400))
            .unwrap();
        assert_eq!(id1, WindowId(100));
        assert_eq!(id2, WindowId(101));
        assert_eq!(manager.window_count(), 2);

        // Hook error leaves window registry unchanged.
        *hooks.fail_create.lock().unwrap() = true;
        assert!(matches!(
            manager.create_window_native(OhosCreateWindowConfig::dialog("win_fail", 400, 300)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(manager.window_count(), 2);
        *hooks.fail_create.lock().unwrap() = false;

        // Destroy one window independently; sibling stays alive.
        *hooks.fail_destroy.lock().unwrap() = true;
        assert!(matches!(
            manager.close_window_native(id1),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(manager.get_window(id1).is_some());
        *hooks.fail_destroy.lock().unwrap() = false;

        manager.close_window_native(id1).unwrap();
        assert!(manager.get_window(id1).is_none());
        assert!(manager.get_window(id2).is_some());

        // Decor visibility routes through registered hook on PC.
        set_window_decor_visible(100, false).unwrap();
        set_window_decor_visible_for_form_factor(HarmonyFormFactor::Pc2In1, 101, true).unwrap();
        manager.set_window_decor_visible(101, false).unwrap();
        let mut chain = ImmersiveTitlebarChain::new(1280.0, 800.0).unwrap();
        chain.hide_window_decor_native(101).unwrap();
        assert_eq!(chain.completed_steps(), vec![TitlebarStep::DecorHidden]);

        assert_eq!(
            *hooks.created.lock().unwrap(),
            vec![(100, "win_a".to_owned()), (101, "win_b".to_owned())]
        );
        assert_eq!(
            *hooks.destroyed.lock().unwrap(),
            vec![(100, "win_a".to_owned())]
        );
        assert_eq!(
            *hooks.decor_calls.lock().unwrap(),
            vec![(100, false), (101, true), (101, false), (101, false)]
        );
    }

    #[test]
    fn mobile_rejects_pc_multi_window_hooks() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::harmonyos::pc_ffi::{
            OHOS_WINDOW_DECOR_EXT, OhosPcWindowHooks, clear_pc_window_hooks,
            lock_pc_window_hooks_for_test, register_pc_window_hooks,
            set_window_decor_visible_for_form_factor,
        };

        struct CountingHooks(AtomicUsize);
        impl OhosPcWindowHooks for CountingHooks {
            fn create_window(&self, _config: &OhosCreateWindowConfig) -> Result<u64, FormaError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(77)
            }

            fn destroy_window(&self, _window_id: u64, _name: &str) -> Result<(), FormaError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }

            fn set_window_decor_visible(
                &self,
                _window_id: i32,
                _visible: bool,
            ) -> Result<(), FormaError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        struct ClearHooksGuard;
        impl Drop for ClearHooksGuard {
            fn drop(&mut self) {
                clear_pc_window_hooks();
            }
        }

        let _lock = lock_pc_window_hooks_for_test();
        let _guard = ClearHooksGuard;
        let hooks = Arc::new(CountingHooks(AtomicUsize::new(0)));
        register_pc_window_hooks(hooks.clone());

        let mut mobile = PcMultiWindowManager::new(HarmonyFormFactor::Mobile);
        assert!(matches!(
            mobile.create_window_native(OhosCreateWindowConfig::dialog("sub", 320, 240)),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));
        assert!(matches!(
            mobile.close_window_native(WindowId(77)),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_PC_MULTI_WINDOW_EXT
        ));
        assert!(matches!(
            mobile.set_window_decor_visible(1, false),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_WINDOW_DECOR_EXT
        ));
        assert!(matches!(
            set_window_decor_visible_for_form_factor(HarmonyFormFactor::Mobile, 1, false),
            Err(FormaError::CapabilityDenied { ref extension, .. })
                if extension == OHOS_WINDOW_DECOR_EXT
        ));
        assert_eq!(hooks.0.load(Ordering::SeqCst), 0);
    }
}

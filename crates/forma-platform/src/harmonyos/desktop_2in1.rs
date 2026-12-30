//! PC `2in1` 沉浸式 5 步标题栏守卫与 UDMF 拖拽载荷桥(`SPEC-V3-03-R3`)。
//!
//! 强制顺序:
//! 1. `setWindowDecorVisible(false)` ([`TitlebarStep::DecorHidden`])
//! 2. `setWindowDecorHeight(h)` ([`TitlebarStep::DecorHeightSet`])
//! 3. 上报 `TitlebarAvoidRect` ([`TitlebarStep::AvoidRectReported`])
//! 4. 绑定标题栏拖拽热区 ([`TitlebarStep::DragRegionBound`])
//! 5. 内容顶部应用安全 padding ([`TitlebarStep::SafePaddingApplied`])

use forma_kernel::FormaError;

use crate::harmonyos::pc_ffi::{
    OhosWindowProperties, query_window_avoid_area, query_window_properties,
    set_window_decor_visible, udmf_roundtrip_probe,
};
use crate::harmonyos::stage::{
    HarmonyAvoidArea, HarmonyAvoidAreaType, HarmonySafeInsets, TitlebarAvoidRect,
};

/// 单次 UDMF 拖拽允许携带的最大 URI 数(防止畸形载荷撑爆内存)。
pub const MAX_UDMF_URIS: usize = 256;
/// 单次 UDMF 拖拽允许携带的最大 MIME 数。
pub const MAX_UDMF_MIMES: usize = 64;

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
}

//! 滚动容器契约(platform-dlp §3.2 第三族「集合视图」邻域)。
//!
//! 契约只声明「滚动容器是什么」:方向、内容间距、滚轮步进、AX 角色与焦点,
//! 不落像素、不持有偏移量——偏移量是宿主/引擎状态(ADR-007 滚动语义),
//! 前端(Forma-TS / Forma-Rust)、DLP 与宿主共同消费本契约。
//!
//! 设计文档:`docs/design/PHASE-2-SCROLLVIEW-CONTRACT-DESIGN.md`。

use alloc::string::String;

use forma_kernel::Role;

/// 滚动方向。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ScrollOrientation {
    /// 纵向滚动(默认;内容自上而下)。
    #[default]
    Vertical,
    /// 横向滚动(内容自左而右)。
    Horizontal,
}

impl ScrollOrientation {
    /// 全部方向(测试与 DLP 校验遍历用)。
    pub const ALL: [ScrollOrientation; 2] = [Self::Vertical, Self::Horizontal];

    /// 是否纵向。
    pub fn is_vertical(self) -> bool {
        matches!(self, ScrollOrientation::Vertical)
    }
}

/// 滚动容器契约(无像素、无偏移;宿主独占滚动状态)。
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollViewProps {
    /// 滚动方向。
    pub orientation: ScrollOrientation,
    /// 内容项间距(dp)。
    pub gap_dp: f32,
    /// 容器内边距(dp)。
    pub padding_dp: f32,
    /// 滚轮单步(dp);宿主按平台覆盖(触摸板/鼠标滚轮/PageDown)。
    pub wheel_step_dp: f32,
    /// 是否可聚焦(键盘 PageUp/PageDown 与焦点环目标)。
    pub focusable: bool,
    /// AX 角色;默认为 [`Role::Generic`],列表/导航场景由宿主覆写。
    pub role: Role,
    /// 可访问名称(P2 必需:空串会被 `MissingAccessibleName` 拒绝)。
    pub name: String,
}

impl ScrollViewProps {
    /// 以方向建契约,其余字段取平台中性默认值。
    ///
    /// 默认:gap 8dp、padding 16dp、滚轮步进 24dp、可聚焦、`Role::Generic`、空名。
    pub fn new(orientation: ScrollOrientation) -> Self {
        Self {
            orientation,
            gap_dp: 8.0,
            padding_dp: 16.0,
            wheel_step_dp: 24.0,
            focusable: true,
            role: Role::Generic,
            name: String::new(),
        }
    }

    /// 设置内容间距。
    pub fn with_gap(mut self, gap_dp: f32) -> Self {
        self.gap_dp = gap_dp;
        self
    }

    /// 设置容器内边距。
    pub fn with_padding(mut self, padding_dp: f32) -> Self {
        self.padding_dp = padding_dp;
        self
    }

    /// 设置滚轮单步。
    pub fn with_wheel_step(mut self, wheel_step_dp: f32) -> Self {
        self.wheel_step_dp = wheel_step_dp;
        self
    }

    /// 设置可聚焦性。
    pub fn with_focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// 设置 AX 角色。
    pub fn with_role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    /// 设置可访问名称(P2 校验依据)。
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// 契约声明的 AX 角色(宿主登记语义时使用)。
    pub fn ax_role(&self) -> Role {
        self.role
    }

    /// 契约声明的焦点策略是否为可聚焦。
    pub fn is_focusable(&self) -> bool {
        self.focusable
    }
}

impl Default for ScrollViewProps {
    fn default() -> Self {
        Self::new(ScrollOrientation::Vertical)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn default_is_vertical_with_platform_neutral_values() {
        let props = ScrollViewProps::default();
        assert!(props.orientation.is_vertical());
        assert_eq!(props.gap_dp, 8.0);
        assert_eq!(props.padding_dp, 16.0);
        assert_eq!(props.wheel_step_dp, 24.0);
        assert!(props.focusable);
        assert_eq!(props.ax_role(), Role::Generic);
        assert!(props.name.is_empty());
    }

    #[test]
    fn horizontal_orientation_reports_not_vertical() {
        let props = ScrollViewProps::new(ScrollOrientation::Horizontal);
        assert!(!props.orientation.is_vertical());
        assert_eq!(ScrollOrientation::ALL.len(), 2);
    }

    #[test]
    fn builders_override_fields() {
        let props = ScrollViewProps::new(ScrollOrientation::Horizontal)
            .with_gap(12.0)
            .with_padding(0.0)
            .with_wheel_step(48.0)
            .with_focusable(false)
            .with_role(Role::List)
            .with_name("横向列表");
        assert_eq!(props.gap_dp, 12.0);
        assert_eq!(props.padding_dp, 0.0);
        assert_eq!(props.wheel_step_dp, 48.0);
        assert!(!props.is_focusable());
        assert_eq!(props.ax_role(), Role::List);
        assert_eq!(props.name, "横向列表");
    }
}

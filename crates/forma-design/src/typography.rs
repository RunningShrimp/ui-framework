//! 字号阶梯语义角色(platform-dlp §3.3 三层令牌之「排版」维度)。
//!
//! DLP 的 [`crate::dlp::TypeScale`] 只存字号档位;业务/演示代码不应直接
//! 硬编码 `font_size`,而应声明语义角色([`TextRole`]),由适配层(L6
//! `forma-ax`)折算成文本引擎样式。本模块只定义角色与档位解析,不依赖
//! 文本引擎(红线 2:design 仅依赖 kernel)。

use crate::dlp::TypeScale;

/// 文本语义角色(与 [`TypeScale`] 三档一一对应)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextRole {
    /// 标题(页面/卡片级)。
    Title,
    /// 正文(默认阅读文本)。
    Body,
    /// 说明/脚注(次要信息)。
    Caption,
}

impl TypeScale {
    /// 按语义角色取字号(px)。
    #[must_use]
    pub const fn font_size(self, role: TextRole) -> u16 {
        match role {
            TextRole::Title => self.title,
            TextRole::Body => self.body,
            TextRole::Caption => self.caption,
        }
    }

    /// 按语义角色计算行高(px):`字号 × line_height_pct / 100`。
    #[must_use]
    pub fn line_height_px(self, role: TextRole) -> f32 {
        let size = f32::from(self.font_size(role));
        size * f32::from(self.line_height_pct) / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale() -> TypeScale {
        TypeScale {
            body: 16,
            title: 28,
            caption: 12,
            line_height_pct: 150,
        }
    }

    #[test]
    fn font_size_resolves_by_role() {
        let s = scale();
        assert_eq!(s.font_size(TextRole::Title), 28);
        assert_eq!(s.font_size(TextRole::Body), 16);
        assert_eq!(s.font_size(TextRole::Caption), 12);
    }

    #[test]
    fn line_height_is_size_times_pct() {
        let s = scale();
        assert!((s.line_height_px(TextRole::Body) - 24.0).abs() < f32::EPSILON);
        assert!((s.line_height_px(TextRole::Title) - 42.0).abs() < f32::EPSILON);
    }

    #[test]
    fn line_height_handles_100_pct() {
        let s = TypeScale {
            body: 10,
            title: 20,
            caption: 8,
            line_height_pct: 100,
        };
        assert!((s.line_height_px(TextRole::Caption) - 8.0).abs() < f32::EPSILON);
    }
}

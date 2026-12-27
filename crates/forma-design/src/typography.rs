//! 字号阶梯语义角色(platform-dlp §3.3 三层令牌之「排版」维度)。
//!
//! DLP 的 [`crate::dlp::TypeScale`] 只存字号档位;业务/演示代码不应直接
//! 硬编码 `font_size`,而应声明语义角色([`TextRole`]),由适配层(L6
//! `forma-ax`)折算成文本引擎样式。本模块只定义角色与档位解析,不依赖
//! 文本引擎(红线 2:design 仅依赖 kernel)。

use crate::dlp::TypeScale;

/// 文本语义角色(platform-dlp §3.3; 保留原有 3 档并扩展 Display/Headline/Label/Mono)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextRole {
    /// 展示级大标题(hero / KPI 数值)。
    Display,
    /// 区块主标题。
    Headline,
    /// 标题(页面/卡片级)。
    Title,
    /// 正文(默认阅读文本)。
    Body,
    /// 控件/表单标签。
    Label,
    /// 说明/脚注(次要信息)。
    Caption,
    /// 等宽代码/日志文本。
    Mono,
}

impl TextRole {
    /// 是否应采用等宽字体栈。
    #[must_use]
    pub const fn is_monospace(self) -> bool {
        matches!(self, Self::Mono)
    }
}

impl TypeScale {
    /// 按语义角色取字号(px)。
    #[must_use]
    pub const fn font_size(self, role: TextRole) -> u16 {
        match role {
            TextRole::Display => self.title.saturating_add(8),
            TextRole::Headline => self.title.saturating_add(4),
            TextRole::Title => self.title,
            TextRole::Body | TextRole::Mono => self.body,
            TextRole::Label => self.body.saturating_sub(1),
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

/// 语义角色的字重(platform-dlp §3.3:标题取 semibold 600,标签 500,正文/说明/等宽取 400)。
#[must_use]
pub const fn role_weight(role: TextRole) -> u16 {
    match role {
        TextRole::Display => 700,
        TextRole::Headline | TextRole::Title => 600,
        TextRole::Label => 500,
        TextRole::Body | TextRole::Caption | TextRole::Mono => 400,
    }
}

/// 语义角色的完整排版三元组 `(字号 px, 字重, 行高 px)`(对拍 M11 §2.1)。
///
/// 这是「语义角色 → 排版数值」的唯一算法定义:Forma-TS 宿主、Forma-Rust
/// DSL 与 L6 适配层都从这里取值,保证双前端同一棵树的排版逐值相等。
#[must_use]
pub fn text_metrics(scale: TypeScale, role: TextRole) -> (f32, u16, f32) {
    (
        f32::from(scale.font_size(role)),
        role_weight(role),
        scale.line_height_px(role),
    )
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
        assert_eq!(s.font_size(TextRole::Display), 36);
        assert_eq!(s.font_size(TextRole::Headline), 32);
        assert_eq!(s.font_size(TextRole::Label), 15);
        assert_eq!(s.font_size(TextRole::Mono), 16);
        assert!(TextRole::Mono.is_monospace());
        assert!(!TextRole::Body.is_monospace());
        assert_eq!(role_weight(TextRole::Display), 700);
        assert_eq!(role_weight(TextRole::Label), 500);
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

    // 对拍 M11:三元组与字号表同源,标题 semibold、其余 regular。
    #[test]
    fn text_metrics_follows_type_scale() {
        let s = scale();
        for (role, size) in [
            (TextRole::Title, 28u16),
            (TextRole::Body, 16),
            (TextRole::Caption, 12),
        ] {
            let (font_size, weight, line_height) = text_metrics(s, role);
            assert_eq!(font_size, f32::from(size));
            assert_eq!(weight, if role == TextRole::Title { 600 } else { 400 });
            assert!((line_height - s.line_height_px(role)).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn text_metrics_changes_with_scale() {
        let bigger = TypeScale {
            body: 20,
            title: 32,
            caption: 14,
            line_height_pct: 150,
        };
        let body = text_metrics(bigger, TextRole::Body);
        assert!(body.0 > text_metrics(scale(), TextRole::Body).0);
        assert!((body.2 - 30.0).abs() < f32::EPSILON);
    }
}

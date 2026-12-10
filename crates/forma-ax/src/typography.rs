//! DLP 排版令牌 → 文本引擎样式适配(platform-dlp §3.3 / L-M4)。
//!
//! design 层(仅依赖 kernel)只定义语义角色与字号档位;文本层只认
//! [`TextStyleSpec`]。本模块是两者唯一适配点(L6 允许同时依赖 design 与
//! text),业务/演示代码据此避免硬编码字号与行高。

use forma_design::dlp::Tokens;
use forma_design::typography::{TextRole, text_metrics};
use forma_text::{FontStack, TextStyleSpec};

/// 把 DLP Token 的语义字号折算为文本引擎样式(字号/字重/行高)。
///
/// 行高 = `字号 × type_scale.line_height_pct / 100`;字体栈固定内嵌
/// Noto Sans(跨平台确定性,见 `forma-text` spec 注释)。
#[must_use]
pub fn text_style(tokens: &Tokens, role: TextRole) -> TextStyleSpec {
    // 对拍 M11:字号、字重、行高只从设计层唯一出口取(与双前端同源)。
    let (font_size, weight, line_height) = text_metrics(tokens.type_scale, role);
    TextStyleSpec {
        font_size,
        weight,
        stack: FontStack::EmbeddedNotoSans,
        line_height_px: Some(line_height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forma_design::dlp::{DefaultPack, DesignLanguagePack};

    #[test]
    fn body_style_matches_type_scale() {
        let tokens = DefaultPack.tokens();
        let style = text_style(&tokens, TextRole::Body);
        assert_eq!(style.font_size, f32::from(tokens.type_scale.body));
        assert_eq!(
            style.line_height_px,
            Some(tokens.type_scale.line_height_px(TextRole::Body))
        );
        assert_eq!(style.weight, 400);
    }

    #[test]
    fn title_style_uses_semibold_weight() {
        let tokens = DefaultPack.tokens();
        assert_eq!(text_style(&tokens, TextRole::Title).weight, 600);
    }

    #[test]
    fn caption_style_uses_caption_size() {
        let tokens = DefaultPack.tokens();
        let style = text_style(&tokens, TextRole::Caption);
        assert_eq!(style.font_size, f32::from(tokens.type_scale.caption));
    }
}

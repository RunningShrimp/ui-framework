//! ContentClamp 求解器(core-engine §4.4 EI-03):正文行宽钳制是一等布局参数。
//!
//! 钳制在布局期以 `min/max width` 注入 Taffy 风格生效,而非渲染期裁剪。
//! 占位度量常数说明见 [`content_clamp`]。

use taffy::{Dimension, Style};

/// 一段正文的行宽钳制结果(dp)。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContentClamp {
    /// 最小舒适行宽。
    pub min_width: f32,
    /// 最大舒适行宽(超出行高截断由文本层负责,布局层只保证框宽)。
    pub max_width: f32,
}

/// 按 §4.4 EI-03 计算正文行宽钳制。
///
/// 拉丁正文 45–75ch(ch ≈ 0.6 × 字号,占位常数);CJK 正文 25–40 字(字宽 = 字号)。
/// 两个常数在 forma-text 落地真实字形度量后替换为 L1 ShapeCache 提供的实际 advance。
#[must_use]
pub fn content_clamp(font_px: f32, cjk: bool) -> ContentClamp {
    let (min_cols, max_cols, char_px) = if cjk {
        (25.0, 40.0, font_px)
    } else {
        (45.0, 75.0, font_px * 0.6)
    };
    ContentClamp {
        min_width: min_cols * char_px,
        max_width: max_cols * char_px,
    }
}

impl ContentClamp {
    /// 把钳制写入 Taffy 风格的 `min/max width`(布局期一等参数,§4.4)。
    pub fn apply(&self, style: &mut Style) {
        style.min_size.width = Dimension::length(self.min_width);
        style.max_size.width = Dimension::length(self.max_width);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)] // 行为化测试允许断言式解包
    use super::*;

    // §4.4 的 ch 预算是十进制契约(0.6/字号相乘),f32 表示有尾数噪声,断言用容差。
    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    // §4.4 EI-03:拉丁正文钳到 45–75ch。
    #[test]
    fn clamp_latin_bounds_45_75ch() {
        let clamp = content_clamp(16.0, false);
        assert!(approx(clamp.min_width, 432.0)); // 45 × 0.6 × 16
        assert!(approx(clamp.max_width, 720.0)); // 75 × 0.6 × 16
    }

    // §4.4 EI-03:CJK 正文钳到 25–40 字。
    #[test]
    fn clamp_cjk_bounds_25_40() {
        let clamp = content_clamp(16.0, true);
        assert!(approx(clamp.min_width, 400.0)); // 25 × 16
        assert!(approx(clamp.max_width, 640.0)); // 40 × 16
    }

    // apply 落在 min/max width 上,布局期生效。
    #[test]
    fn apply_sets_min_max_width() {
        let mut style = Style::default();
        content_clamp(16.0, false).apply(&mut style);
        let min = style.min_size.width.into_option().unwrap();
        let max = style.max_size.width.into_option().unwrap();
        assert!(approx(min, 432.0) && approx(max, 720.0));
    }
}

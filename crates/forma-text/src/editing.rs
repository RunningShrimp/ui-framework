//! Grapheme 安全编辑与光标原语(`SPEC-03-R2.4`)。
//!
//! 零外部依赖实现 UAX #29 核心字素簇边界规则:
//! - GB3: `CR × LF`
//! - GB4/GB5: 控制字符前后断行
//! - GB6/GB7/GB8: Hangul L/V/T/LV/LVT 组合
//! - GB9: `× (Extend | ZWJ)`(组合变音符、变体选择符、肤色修饰、Tag 序列)
//! - GB11: `Extended_Pictographic Extend* ZWJ × Extended_Pictographic`
//! - GB12/GB13: Regional Indicator 成对国旗序列(`🇨🇳`)
//!
//! 保证 `"👨‍👩‍👧‍👦"`、`"🇨🇳"`、`"e\u{0301}"` 在光标移动/退格/省略号截断中保持完整。

use std::cell::RefCell;

use forma_kernel::Rect;

use crate::engine::TextEngine;
use crate::spec::{TextAlign, TextSpec};

thread_local! {
    static EDIT_ENGINE: RefCell<TextEngine> = RefCell::new({
        let mut engine = TextEngine::new();
        engine.register_embedded_noto_sans();
        engine
    });
}

/// 将任意字节索引向下钳制到合法 UTF-8 字符边界。
fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// 判断字符是否为 UAX #29 `Control`/`CR`/`LF` 类别。
#[inline]
fn is_control(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x0000..=0x001F
            | 0x007F..=0x009F
            | 0x00AD
            | 0x061C
            | 0x180E
            | 0x200B
            | 0x200E..=0x200F
            | 0x2028..=0x202E
            | 0x2060..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
    )
}

/// 判断字符是否为 UAX #29 `Extend` 类别(覆盖组合音标、变体选择符、肤色、Tag 等)。
#[inline]
fn is_extend(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x0900..=0x0902
            | 0x093A
            | 0x093C
            | 0x0941..=0x0948
            | 0x094D
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200C
            | 0x20D0..=0x20FF
            | 0x302A..=0x302F
            | 0x3099..=0x309A
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

/// 判断字符是否为零宽连字 `ZWJ`(`U+200D`)。
#[inline]
fn is_zwj(ch: char) -> bool {
    ch == '\u{200D}'
}

/// 判断字符是否为区域指示符(`U+1F1E6..=U+1F1FF`,国旗双字素组件)。
#[inline]
fn is_regional_indicator(ch: char) -> bool {
    matches!(ch as u32, 0x1F1E6..=0x1F1FF)
}

/// 判断字符是否属于 `Extended_Pictographic`(用于 ZWJ Emoji 序列判断)。
#[inline]
fn is_extended_pictographic(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x21AA
            | 0x2300..=0x23FF
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2600..=0x27BF
            | 0x2B00..=0x2BFF
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

/// Hangul 音节类别(UAX #29 GB6–GB8)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hangul {
    None,
    L,
    V,
    T,
    Lv,
    Lvt,
}

#[inline]
fn hangul_class(ch: char) -> Hangul {
    let cp = ch as u32;
    match cp {
        0x1100..=0x115F | 0xA960..=0xA97C => Hangul::L,
        0x1160..=0x11A7 | 0xD7B0..=0xD7C6 => Hangul::V,
        0x11A8..=0x11FF | 0xD7CB..=0xD7FB => Hangul::T,
        0xAC00..=0xD7A3 => {
            if (cp - 0xAC00).is_multiple_of(28) {
                Hangul::Lv
            } else {
                Hangul::Lvt
            }
        }
        _ => Hangul::None,
    }
}

/// 收集文本全部合法字素簇边界(含 `0` 与 `text.len()`)。
pub(crate) fn grapheme_boundaries(text: &str) -> Vec<usize> {
    let mut bounds = Vec::with_capacity(text.len() + 1);
    bounds.push(0);
    if text.is_empty() {
        return bounds;
    }

    let mut iter = text.char_indices();
    let Some((_, mut prev)) = iter.next() else {
        return bounds;
    };

    // 状态:GB11(Extended_Pictographic Extend* ZWJ × Extended_Pictographic)
    let mut seen_ext_pict = is_extended_pictographic(prev);
    let mut seen_ext_pict_zwj = false;
    // 状态:GB12/GB13(连续 Regional Indicator 计数)
    let mut ri_run = usize::from(is_regional_indicator(prev));

    for (idx, curr) in iter {
        let should_break = if prev == '\r' && curr == '\n' {
            // GB3
            false
        } else if prev == '\r' || prev == '\n' || is_control(prev) {
            // GB4
            true
        } else if curr == '\r' || curr == '\n' || is_control(curr) {
            // GB5
            true
        } else if matches!(
            (hangul_class(prev), hangul_class(curr)),
            (Hangul::L, Hangul::L | Hangul::V | Hangul::Lv | Hangul::Lvt)
                | (Hangul::Lv | Hangul::V, Hangul::V | Hangul::T)
                | (Hangul::Lvt | Hangul::T, Hangul::T)
        ) {
            // GB6/GB7/GB8
            false
        } else if is_extend(curr) || is_zwj(curr) {
            // GB9
            false
        } else if seen_ext_pict_zwj && is_extended_pictographic(curr) {
            // GB11
            false
        } else if is_regional_indicator(prev) && is_regional_indicator(curr) {
            // GB12/GB13:仅奇数个连续 RI 后不切断
            ri_run.is_multiple_of(2)
        } else {
            // GB999
            true
        };

        if should_break {
            bounds.push(idx);
            seen_ext_pict = is_extended_pictographic(curr);
            seen_ext_pict_zwj = false;
            ri_run = usize::from(is_regional_indicator(curr));
        } else {
            if is_zwj(curr) && seen_ext_pict {
                seen_ext_pict_zwj = true;
            } else if is_extend(curr) {
                // 保持 seen_ext_pict 不变,允许 Extend 穿过
            } else if seen_ext_pict_zwj && is_extended_pictographic(curr) {
                seen_ext_pict = true;
                seen_ext_pict_zwj = false;
            } else {
                seen_ext_pict = is_extended_pictographic(curr);
                seen_ext_pict_zwj = false;
            }
            if is_regional_indicator(curr) {
                ri_run += 1;
            } else {
                ri_run = 0;
            }
        }
        prev = curr;
    }

    bounds.push(text.len());
    bounds
}

/// 返回 `byte_idx` 之前最近的一个字素簇边界字节偏移。
///
/// 若 `byte_idx == 0` 返回 `0`;若处于字素簇或 UTF-8 序列中间,
/// 返回该簇起始偏移(确保 `"👨‍👩‍👧‍👦"`/`"🇨🇳"`/`"e\u{0301}"` 一次退格完整删除)。
pub fn prev_grapheme_boundary(text: &str, byte_idx: usize) -> usize {
    if text.is_empty() || byte_idx == 0 {
        return 0;
    }
    let target = clamp_char_boundary(text, byte_idx);
    if target == 0 {
        return 0;
    }
    let bounds = grapheme_boundaries(text);
    bounds
        .iter()
        .copied()
        .rev()
        .find(|&b| b < target)
        .unwrap_or(0)
}

/// 返回 `byte_idx` 之后最近的一个字素簇边界字节偏移。
///
/// 若 `byte_idx >= text.len()` 返回 `text.len()`。
pub fn next_grapheme_boundary(text: &str, byte_idx: usize) -> usize {
    if text.is_empty() || byte_idx >= text.len() {
        return text.len();
    }
    let target = clamp_char_boundary(text, byte_idx);
    let bounds = grapheme_boundaries(text);
    bounds
        .iter()
        .copied()
        .find(|&b| b > target)
        .unwrap_or(text.len())
}

/// 将字节偏移吸附到最近的合法字素簇边界(优先向下吸附到所在簇起点)。
pub(crate) fn snap_to_grapheme_boundary(text: &str, byte_idx: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let target = byte_idx.min(text.len());
    let bounds = grapheme_boundaries(text);
    match bounds.binary_search(&target) {
        Ok(i) => bounds[i],
        Err(i) => {
            if i == 0 {
                0
            } else {
                bounds[i - 1]
            }
        }
    }
}

/// 词边界字符分类。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WordClass {
    Word,
    Space,
    Punct,
}

fn classify_cluster(cluster: &str) -> WordClass {
    let mut chars = cluster.chars();
    let Some(first) = chars.next() else {
        return WordClass::Punct;
    };
    if first.is_alphanumeric() || first == '_' {
        WordClass::Word
    } else if first.is_whitespace() {
        WordClass::Space
    } else {
        WordClass::Punct
    }
}

/// 返回包含 `byte_idx` 的词区间 `(start, end)`(合法 UTF-8 字素簇边界)。
pub fn word_boundaries(text: &str, byte_idx: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let bounds = grapheme_boundaries(text);
    if bounds.len() < 2 {
        return (0, text.len());
    }
    let clamped = byte_idx.min(text.len());
    let mut cluster_idx = match bounds.binary_search(&clamped) {
        Ok(i) => i.min(bounds.len() - 2),
        Err(i) => i.saturating_sub(1).min(bounds.len() - 2),
    };
    let Some(target_slice) = text.get(bounds[cluster_idx]..bounds[cluster_idx + 1]) else {
        return (0, text.len());
    };
    let class = classify_cluster(target_slice);

    while cluster_idx > 0 {
        let Some(prev_slice) = text.get(bounds[cluster_idx - 1]..bounds[cluster_idx]) else {
            break;
        };
        if classify_cluster(prev_slice) == class {
            cluster_idx -= 1;
        } else {
            break;
        }
    }
    let start = bounds[cluster_idx];

    let mut end_idx = cluster_idx + 1;
    while end_idx < bounds.len() - 1 {
        let Some(next_slice) = text.get(bounds[end_idx]..bounds[end_idx + 1]) else {
            break;
        };
        if classify_cluster(next_slice) == class {
            end_idx += 1;
        } else {
            break;
        }
    }
    let end = bounds[end_idx];
    (start, end)
}

/// 按逻辑坐标 `(x, y)` 命中测试光标位置(复用调用方 [`TextEngine`],避免分配线程局部重复字体表)。
pub fn point_to_caret_with_engine(
    engine: &mut TextEngine,
    text: &str,
    spec: &TextSpec,
    x: f32,
    y: f32,
) -> usize {
    if text.is_empty() {
        return 0;
    }
    engine.point_to_caret(text, spec, x, y)
}

/// 按逻辑坐标 `(x, y)` 命中测试光标位置,返回合法字素簇/UTF-8 字节边界。
pub fn point_to_caret(text: &str, spec: &TextSpec, x: f32, y: f32) -> usize {
    if text.is_empty() {
        return 0;
    }
    EDIT_ENGINE.with(|cell| {
        if let Ok(mut engine) = cell.try_borrow_mut() {
            point_to_caret_with_engine(&mut engine, text, spec, x, y)
        } else {
            let mut engine = TextEngine::new();
            engine.register_embedded_noto_sans();
            point_to_caret_with_engine(&mut engine, text, spec, x, y)
        }
    })
}

/// 将光标向上移动一行(复用调用方 [`TextEngine`],避免分配线程局部重复字体表)。
pub fn line_up_with_engine(
    engine: &mut TextEngine,
    text: &str,
    spec: &TextSpec,
    caret: usize,
    preferred_x: Option<f32>,
) -> usize {
    if text.is_empty() {
        return 0;
    }
    engine.line_up(text, spec, caret, preferred_x)
}

/// 将光标向上移动一行,可选保持 `preferred_x`(逻辑像素)。
pub fn line_up(text: &str, spec: &TextSpec, caret: usize, preferred_x: Option<f32>) -> usize {
    if text.is_empty() {
        return 0;
    }
    EDIT_ENGINE.with(|cell| {
        if let Ok(mut engine) = cell.try_borrow_mut() {
            line_up_with_engine(&mut engine, text, spec, caret, preferred_x)
        } else {
            let mut engine = TextEngine::new();
            engine.register_embedded_noto_sans();
            line_up_with_engine(&mut engine, text, spec, caret, preferred_x)
        }
    })
}

/// 将光标向下移动一行(复用调用方 [`TextEngine`],避免分配线程局部重复字体表)。
pub fn line_down_with_engine(
    engine: &mut TextEngine,
    text: &str,
    spec: &TextSpec,
    caret: usize,
    preferred_x: Option<f32>,
) -> usize {
    if text.is_empty() {
        return 0;
    }
    engine.line_down(text, spec, caret, preferred_x)
}

/// 将光标向下移动一行,可选保持 `preferred_x`(逻辑像素)。
pub fn line_down(text: &str, spec: &TextSpec, caret: usize, preferred_x: Option<f32>) -> usize {
    if text.is_empty() {
        return 0;
    }
    EDIT_ENGINE.with(|cell| {
        if let Ok(mut engine) = cell.try_borrow_mut() {
            line_down_with_engine(&mut engine, text, spec, caret, preferred_x)
        } else {
            let mut engine = TextEngine::new();
            engine.register_embedded_noto_sans();
            line_down_with_engine(&mut engine, text, spec, caret, preferred_x)
        }
    })
}

/// 计算空文本输入框的光标矩形(始终非空,`height > 0.0`, `width > 0.0`)。
pub fn caret_rect_for_empty(spec: &TextSpec) -> Rect {
    let scale = spec.effective_scale();
    let font_size = spec.effective_font_size();
    let line_height = spec.effective_line_height().unwrap_or(font_size * 1.2);
    let width = 2.0 * scale;
    let x = match (spec.align, spec.available_width) {
        (TextAlign::Center, Some(w)) if w.is_finite() && w > 0.0 => (w * scale) * 0.5,
        (TextAlign::End, Some(w)) if w.is_finite() && w > 0.0 => (w * scale - width).max(0.0),
        _ => 0.0,
    };
    Rect {
        x,
        y: 0.0,
        width,
        height: (line_height * scale).max(1.0),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn with_engine_helpers_match_convenience_wrappers_without_thread_local() {
        let mut engine = TextEngine::new();
        engine.register_embedded_noto_sans();
        let spec = TextSpec {
            font_size: 14.0,
            ..TextSpec::default()
        };
        let multi = "alpha line\nbeta line\ngamma line";
        let end = point_to_caret_with_engine(&mut engine, multi, &spec, 200.0, 4.0);
        assert_eq!(end, point_to_caret(multi, &spec, 200.0, 4.0));
        let down = line_down_with_engine(&mut engine, multi, &spec, 2, None);
        assert_eq!(down, line_down(multi, &spec, 2, None));
        let up = line_up_with_engine(&mut engine, multi, &spec, down, None);
        assert_eq!(up, line_up(multi, &spec, down, None));
    }
}

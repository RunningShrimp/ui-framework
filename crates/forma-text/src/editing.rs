//! Grapheme 安全编辑原语(`SPEC-03-R2.4`)。
//!
//! 委托 `unicode-segmentation` 实现完整 UAX #29 字素簇边界规则,
//! 保证 `"👨‍👩‍👧‍👦"`、`"🇨🇳"`、`"e\u{0301}"` 在光标移动与退格中保持完整,
//! 且单步导航零堆分配。

use unicode_segmentation::UnicodeSegmentation;

/// 将任意字节索引向下钳制到合法 UTF-8 字符边界。
fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// 收集文本全部合法字素簇边界(含 `0` 与 `text.len()`),供省略号二分截断使用。
pub(crate) fn grapheme_boundaries(text: &str) -> Vec<usize> {
    if text.is_empty() {
        return vec![0];
    }
    text.grapheme_indices(true)
        .map(|(idx, _)| idx)
        .chain(core::iter::once(text.len()))
        .collect()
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
    // 遍历全文而非切片 `text[..target]`,避免在多字符字素簇内部误判边界。
    text.grapheme_indices(true)
        .map(|(idx, _)| idx)
        .take_while(|&idx| idx < target)
        .last()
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
    text.grapheme_indices(true)
        .map(|(idx, _)| idx)
        .find(|&idx| idx > target)
        .unwrap_or(text.len())
}

/// 将字节偏移吸附到最近的合法字素簇边界(优先向下吸附到所在簇起点)。
pub(crate) fn snap_to_grapheme_boundary(text: &str, byte_idx: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let target = byte_idx.min(text.len());
    if target == text.len() {
        return text.len();
    }
    let mut prev = 0;
    for (idx, _) in text.grapheme_indices(true) {
        if idx == target {
            return idx;
        }
        if idx > target {
            return prev;
        }
        prev = idx;
    }
    prev
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn grapheme_boundaries_preserve_zwj_combining_flags_and_crlf() {
        let family = "👨‍👩‍👧‍👦";
        let text = format!("a{family}e\u{0301}🇨🇳🇺🇸\r\nb");
        let after_family = 1 + family.len();
        let after_accent = after_family + "e\u{0301}".len();
        let after_cn = after_accent + "🇨🇳".len();
        let after_us = after_cn + "🇺🇸".len();
        let after_crlf = after_us + 2;

        assert_eq!(
            grapheme_boundaries(&text),
            vec![
                0,
                1,
                after_family,
                after_accent,
                after_cn,
                after_us,
                after_crlf,
                text.len()
            ]
        );
        assert_eq!(prev_grapheme_boundary(&text, 0), 0);
        assert_eq!(prev_grapheme_boundary(&text, after_family), 1);
        assert_eq!(prev_grapheme_boundary(&text, 1 + 4), 1);
        assert_eq!(next_grapheme_boundary(&text, 1), after_family);
        assert_eq!(next_grapheme_boundary(&text, 1 + 4), after_family);
        assert_eq!(prev_grapheme_boundary(&text, after_us), after_cn);
        assert_eq!(next_grapheme_boundary(&text, after_cn), after_us);
        assert_eq!(prev_grapheme_boundary(&text, after_crlf), after_us);
        assert_eq!(next_grapheme_boundary(&text, after_us), after_crlf);
        assert_eq!(next_grapheme_boundary(&text, text.len() + 10), text.len());

        assert_eq!(snap_to_grapheme_boundary(&text, 1 + 4), 1);
        assert_eq!(snap_to_grapheme_boundary(&text, after_family), after_family);
        assert_eq!(snap_to_grapheme_boundary(&text, after_us + 1), after_us);
        assert_eq!(snap_to_grapheme_boundary(&text, text.len() + 5), text.len());
        assert_eq!(snap_to_grapheme_boundary("", 3), 0);
        assert_eq!(grapheme_boundaries(""), vec![0]);
    }
}

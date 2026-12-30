//! Grapheme 安全编辑原语(`SPEC-03-R2.4`)。
//!
//! 委托 `unicode-segmentation` 实现完整 UAX #29 字素簇边界规则,
//! 保证 `"👨‍👩‍👧‍👦"`、`"🇨🇳"`、`"e\u{0301}"` 在光标移动与退格中保持完整,
//! 且单步导航零堆分配。

use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};

const GRAPHEME_CHUNK_BYTES: usize = 64;

/// 将任意字节索引向下钳制到合法 UTF-8 字符边界。
pub(crate) fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// 将任意字节索引向上对齐到合法 UTF-8 字符边界(上限 `text.len()`)。
pub(crate) fn ceil_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(text.len());
    while idx < text.len() && !text.is_char_boundary(idx) {
        idx += 1;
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

/// 从光标位置向外分块推进 `GraphemeCursor`,避免 `O(N)` 从 byte 0 扫到末尾。
fn step_grapheme_boundary(text: &str, byte_idx: usize, forward: bool) -> usize {
    let len = text.len();
    if text.is_empty() {
        return 0;
    }
    let target = clamp_char_boundary(text, byte_idx);
    if !forward && target == 0 {
        return 0;
    }
    if forward && target >= len {
        return len;
    }
    let fallback = if forward { len } else { 0 };
    let mut cursor = GraphemeCursor::new(target, len, true);
    let mut chunk_start = clamp_char_boundary(text, target.saturating_sub(GRAPHEME_CHUNK_BYTES));
    let mut chunk_end =
        ceil_char_boundary(text, target.saturating_add(GRAPHEME_CHUNK_BYTES).min(len));
    let mut chunk_len = GRAPHEME_CHUNK_BYTES;
    let mut last_pre_ctx_end: Option<usize> = None;

    loop {
        let chunk = text.get(chunk_start..chunk_end).unwrap_or("");
        let step = if forward {
            cursor.next_boundary(chunk, chunk_start)
        } else {
            cursor.prev_boundary(chunk, chunk_start)
        };
        match step {
            Ok(Some(boundary)) => return boundary,
            Ok(None) => return fallback,
            Err(GraphemeIncomplete::PrevChunk) => {
                if chunk_start == 0 {
                    return 0;
                }
                let new_start = clamp_char_boundary(text, chunk_start.saturating_sub(chunk_len));
                if new_start >= chunk_start {
                    return 0;
                }
                chunk_end = chunk_start;
                chunk_start = new_start;
                chunk_len = chunk_len.saturating_mul(2);
            }
            Err(GraphemeIncomplete::NextChunk) => {
                if chunk_end >= len {
                    return len;
                }
                let new_end =
                    ceil_char_boundary(text, chunk_end.saturating_add(chunk_len).min(len));
                if new_end <= chunk_end {
                    return len;
                }
                chunk_start = chunk_end;
                chunk_end = new_end;
                chunk_len = chunk_len.saturating_mul(2);
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let end = clamp_char_boundary(text, n);
                if end == 0 || last_pre_ctx_end == Some(end) {
                    cursor.provide_context("", 0);
                    return fallback;
                }
                let ctx_start = clamp_char_boundary(text, end.saturating_sub(chunk_len));
                if ctx_start >= end {
                    return fallback;
                }
                let ctx = text.get(ctx_start..end).unwrap_or("");
                cursor.provide_context(ctx, ctx_start);
                last_pre_ctx_end = Some(end);
                chunk_len = chunk_len.saturating_mul(2);
            }
            Err(GraphemeIncomplete::InvalidOffset) => return fallback,
        }
    }
}

/// 返回 `byte_idx` 之前最近的一个字素簇边界字节偏移。
///
/// 若 `byte_idx == 0` 返回 `0`;若处于字素簇或 UTF-8 序列中间,
/// 返回该簇起始偏移(确保 `"👨‍👩‍👧‍👦"`/`"🇨🇳"`/`"e\u{0301}"` 一次退格完整删除)。
pub fn prev_grapheme_boundary(text: &str, byte_idx: usize) -> usize {
    step_grapheme_boundary(text, byte_idx, false)
}

/// 返回 `byte_idx` 之后最近的一个字素簇边界字节偏移。
///
/// 若 `byte_idx >= text.len()` 返回 `text.len()`。
pub fn next_grapheme_boundary(text: &str, byte_idx: usize) -> usize {
    step_grapheme_boundary(text, byte_idx, true)
}

#[inline]
fn is_han_or_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
    )
}

#[inline]
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || is_han_or_cjk(ch)
}

/// 返回 `byte_idx` 之前最近词的起始字节偏移(跳过空白/标点后回退一个词类区间,零堆分配)。
pub fn prev_word_boundary(text: &str, byte_idx: usize) -> usize {
    let target = clamp_char_boundary(text, byte_idx);
    if target == 0 {
        return 0;
    }
    let Some(prefix) = text.get(..target) else {
        return 0;
    };
    let mut iter = prefix.char_indices().rev();
    let mut in_word = false;
    let mut boundary = 0;
    for (idx, ch) in &mut iter {
        if !in_word {
            if is_word_char(ch) {
                in_word = true;
                boundary = idx;
            }
        } else if is_word_char(ch) {
            boundary = idx;
        } else {
            return boundary;
        }
    }
    if in_word { boundary } else { 0 }
}

/// 返回 `byte_idx` 之后最近词的结束字节偏移(跳过空白/标点后前进一个词类区间,零堆分配)。
pub fn next_word_boundary(text: &str, byte_idx: usize) -> usize {
    let target = clamp_char_boundary(text, byte_idx);
    if target >= text.len() {
        return text.len();
    }
    let Some(suffix) = text.get(target..) else {
        return text.len();
    };
    let mut in_word = false;
    for (rel_idx, ch) in suffix.char_indices() {
        if !in_word {
            if is_word_char(ch) {
                in_word = true;
            }
        } else if !is_word_char(ch) {
            return target + rel_idx;
        }
    }
    text.len()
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
        assert_eq!(grapheme_boundaries(""), vec![0]);

        // GB9c Indic conjunct ("क्ष"), GB11 ZWJ, and GB12/13 RI flag chain exhaustive check.
        let complex = format!("x{family}e\u{0301}🇨🇳🇺🇸🇬🇧क्ष\r\ny");
        let expected = grapheme_boundaries(&complex);
        for offset in 0..=complex.len() {
            let clamped = clamp_char_boundary(&complex, offset);
            let want_prev = expected
                .iter()
                .copied()
                .take_while(|&b| b < clamped)
                .last()
                .unwrap_or(0);
            let want_next = expected
                .iter()
                .copied()
                .find(|&b| b > clamped)
                .unwrap_or(complex.len());
            assert_eq!(
                prev_grapheme_boundary(&complex, offset),
                want_prev,
                "prev mismatch at offset {offset}"
            );
            assert_eq!(
                next_grapheme_boundary(&complex, offset),
                want_next,
                "next mismatch at offset {offset}"
            );
        }

        // Large 100 KB string step stays exact and handles mid-string ZWJ/RI clusters.
        let large = format!("{}{}{}", "a".repeat(50_000), family, "b".repeat(50_000));
        assert_eq!(
            next_grapheme_boundary(&large, 50_000),
            50_000 + family.len()
        );
        assert_eq!(
            prev_grapheme_boundary(&large, 50_000 + family.len()),
            50_000
        );

        // Word boundary helpers cover ASCII identifier, CJK, whitespace, and punctuation.
        let words = "foo_bar  你好, baz!";
        assert_eq!(next_word_boundary(words, 0), 7);
        assert_eq!(next_word_boundary(words, 7), 15);
        assert_eq!(next_word_boundary(words, 15), 20);
        assert_eq!(next_word_boundary(words, 20), words.len());
        assert_eq!(prev_word_boundary(words, words.len()), 17);
        assert_eq!(prev_word_boundary(words, 17), 9);
        assert_eq!(prev_word_boundary(words, 9), 0);
        assert_eq!(prev_word_boundary(words, 0), 0);
    }
}

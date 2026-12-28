//! Grapheme 安全编辑原语(`SPEC-03-R2.4`)。
//!
//! 委托 `unicode-segmentation` 实现完整 UAX #29 字素簇边界规则,
//! 保证 `"👨‍👩‍👧‍👦"`、`"🇨🇳"`、`"e\u{0301}"` 在光标移动与退格中保持完整,
//! 且单步导航零堆分配。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use unicode_segmentation::UnicodeSegmentation;

use crate::engine::TextEngine;

static SHARED_FONT_REGISTRY: OnceLock<Mutex<TextEngine>> = OnceLock::new();
static SHARED_FONT_REGISTRY_INIT_COUNT: AtomicUsize = AtomicUsize::new(0);

fn shared_font_registry() -> &'static Mutex<TextEngine> {
    SHARED_FONT_REGISTRY.get_or_init(|| {
        SHARED_FONT_REGISTRY_INIT_COUNT.fetch_add(1, Ordering::SeqCst);
        let mut engine = TextEngine::new();
        engine.register_embedded_noto_sans();
        Mutex::new(engine)
    })
}

/// 返回进程级共享字体注册表的初始化次数(`SPEC-V3-01-AC2`)。
///
/// 由 [`OnceLock`] 保护,多线程并发访问时至多完成 `1` 次初始化。
#[must_use]
pub fn shared_font_registry_init_count() -> usize {
    SHARED_FONT_REGISTRY_INIT_COUNT.load(Ordering::SeqCst)
}

/// 在互斥保护下访问进程级共享 [`TextEngine`] 注册表(`SPEC-V3-01-AC2`)。
pub fn with_shared_font_registry<R>(f: impl FnOnce(&mut TextEngine) -> R) -> R {
    let mut guard = shared_font_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut guard)
}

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

    #[test]
    fn editing_engine_initializes_shared_registry_once_across_threads() {
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    with_shared_font_registry(|engine| engine.cached_face_count())
                })
            })
            .collect();
        for handle in handles {
            let _entries = handle.join().unwrap();
        }
        assert_eq!(shared_font_registry_init_count(), 1);
    }
}

//! forma-syntax — 可选的零依赖增量有状态语法高亮器与跨行括号匹配(ADR-021)。
//!
//! 从 `forma-text` 拆分而出,供编辑器/代码视图按需启用,避免核心文本引擎携带词法表与主题常量。

#![forbid(unsafe_code)]

mod highlight;
mod highlight_langs;
mod highlight_lex;

pub use highlight::{
    DiagnosticRange, DiagnosticSeverity, IncrementalHighlighter, LexerState, SyntaxSpan, TokenSpan,
    find_matching_bracket, find_matching_bracket_for_lang,
};
pub use highlight_langs::{HighlightLang, SyntaxTheme, TokenKind, TokenStyle};

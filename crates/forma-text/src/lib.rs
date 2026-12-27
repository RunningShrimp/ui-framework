//! forma-text — Parley 文本测量与两级 O(1) LRU 确定性缓存
//! ([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md),
//! [SPEC-03 §2](docs/sdd/SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md))。
//!
//! 职责(L1 文本层):Parley/HarfBuzz 塑形测量、O(1) 有界 LRU `ShapeCache` +
//! L2 `LineBreakCache`、字体面元数据缓存、Grapheme 安全编辑原语、
//! 跨平台逐位确定度量(内嵌 OFL 字体)。
//! 依赖面:仅 `forma-kernel` + `parley` + `ttf-parser`(AGENTS.md 登记表);
//! 与 `forma-layout` 零直接耦合,P3 协同点在调度层接线。

#![forbid(unsafe_code)]

pub mod cache;
pub mod editing;
pub mod engine;
pub mod highlight;
pub mod highlight_langs;
mod highlight_lex;
pub mod outline;
pub mod spec;

pub use cache::{CacheStats, TextMeasurement};
pub use editing::{
    caret_rect_for_empty, line_down, line_down_with_engine, line_up, line_up_with_engine,
    next_grapheme_boundary, point_to_caret, point_to_caret_with_engine, prev_grapheme_boundary,
    word_boundaries,
};
pub use engine::{StyledGlyph, StyledOutline, TextEngine};
pub use highlight::{
    DiagnosticRange, DiagnosticSeverity, IncrementalHighlighter, LexerState, TokenSpan,
    find_matching_bracket, find_matching_bracket_for_lang,
};
pub use highlight_langs::{HighlightLang, SyntaxTheme, TokenKind, TokenStyle};
pub use outline::{
    DEFAULT_ITALIC_SKEW, FontFaceMeta, GlyphOutline, OutlineSynthesis, glyph_path,
    glyph_path_with_synthesis, path_is_finite,
};
pub use spec::{
    FontFamily, FontStack, MAX_SHAPE_CACHE_ENTRIES, ShapeKey, TextAlign, TextCacheKey,
    TextOverflow, TextSpanSpec, TextSpec, TextStyleSpec,
};

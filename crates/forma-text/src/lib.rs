//! forma-text — Parley 文本测量与两级 O(1) LRU 确定性缓存
//! ([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md),
//! [SPEC-03 §2](docs/sdd/SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md))。
//!
//! 职责(L1 文本层):Parley/HarfBuzz 塑形测量、O(1) 有界 LRU `ShapeCache` +
//! L2 `LineBreakCache`、字体面元数据缓存、Grapheme 安全编辑原语、
//! 跨平台逐位确定度量(内嵌 OFL 字体)。
//! 依赖面:仅 `forma-kernel` + `parley` + `ttf-parser` + `unicode-segmentation`(AGENTS.md 登记表);
//! 与 `forma-layout` 零直接耦合,P3 协同点在调度层接线。

#![forbid(unsafe_code)]

pub mod cache;
pub mod editing;
pub mod engine;
pub mod font_pack;
pub mod intl;
pub mod outline;
pub mod spec;

pub use cache::{CacheStats, TextMeasurement};
pub use editing::{
    next_grapheme_boundary, next_word_boundary, prev_grapheme_boundary, prev_word_boundary,
};
pub use engine::{
    CaretAffinity, ImeHitTestLine, ShapedGlyphRun, ShapedGlyphRuns, TextEngine, VisualCursorStop,
};
pub use font_pack::{FontPackDescriptor, FontPackKind, FontPackLoadReport, MAX_FONT_PACK_BYTES};
pub use intl::{
    CivilDate, CldrPluralCategory, DateStyle, FormatLocale, NumberFormatOptions,
    cldr_plural_category, format_date, format_number, format_percent, format_plural_message,
};
pub use outline::FontFaceMeta;
pub use spec::{
    FontFamily, FontStack, GlyphRenderConfig, MAX_SHAPE_CACHE_ENTRIES, ShapeKey, TextAlign,
    TextCacheKey, TextDirection, TextOverflow, TextSpanSpec, TextSpec, TextStyleSpec,
};

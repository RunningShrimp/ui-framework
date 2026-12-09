//! forma-text — Parley 文本测量与两级确定性缓存
//! ([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md))。
//!
//! 职责(L3 文本层):Parley/HarfBuzz 塑形测量、L1 `ShapeCache` 与 L2
//! `LineBreakCache` 两级缓存、跨平台逐位确定度量(内嵌 OFL 字体)。
//! 依赖面:仅 `forma-kernel` + `parley`(AGENTS.md 登记表);与
//! `forma-layout` 零直接耦合,P3 协同点在调度层接线。

#![forbid(unsafe_code)]

pub mod cache;
pub mod engine;
pub mod outline;
pub mod spec;

pub use cache::{CacheStats, TextMeasurement};
pub use engine::TextEngine;
pub use spec::{FontStack, MAX_SHAPE_CACHE_ENTRIES, ShapeKey, TextSpanSpec, TextStyleSpec};

//! Self-hosted FormaUI multi-platform Widgetbook workbench (`SPEC-04-R3`).
//!
//! Built with zero HTML/CSS/JS using `forma-rust-dsl` real widgets, embedding a persistent
//! isolated `PreviewViewport` that hosts both `Forma-Rust` and `Forma-TS` stories live.

#![forbid(unsafe_code)]

pub mod addons;
pub mod catalog;
pub mod kits;
pub mod knobs;
pub mod preview;
mod preview_wave8b;
mod preview_wave8c;
mod preview_wave8d;
pub mod router;
pub mod ui;

pub use addons::{
    ALL_PLATFORMS, AddonState, AlignmentAddon, AlignmentOption, BrandMode, BrandStrategyAddon,
    CyberpunkControlDelegate, CyberpunkWorkbenchStyle, DeviceFrameAddon, DevicePreset,
    InspectorFlags, InspectorOverlayAddon, LayoutGuidesAddon, LocaleAddon, LocaleOption,
    PlatformDlpAddon, SUNSET_DTCG_JSON, TextScaleAddon, ThemeMode, ThemeModeAddon, WorkbenchAddon,
    ZoomPanAddon, default_host_platform, load_sunset_dtcg_pack, parse_platform, platform_slug,
};
pub use catalog::{DefaultCatalog, FrontendKind, UseCaseCatalog, UseCaseEntry};
pub use knobs::{KnobSpec, KnobState, KnobValue};
pub use preview::{OverlayEntry, PreviewViewport};
pub use router::RouterState;
pub use ui::{WORKBENCH_HEIGHT, WORKBENCH_WIDTH, WorkbenchApp};

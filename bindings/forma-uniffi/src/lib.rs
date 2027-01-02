//! FormaUI unified multi-language UniFFI binding and cross-language layout engine (`ADR-019`).
//!
//! Zero `.udl` files and zero hand-written `unsafe` code: the crate root invokes
//! `uniffi::setup_scaffolding!()` and exports [`FormaLayoutEngine`], [`ForeignTextMeasurer`],
//! [`FormaSession`], flat DTOs, [`FormaFfiError`], and top-level helpers.

#![deny(unsafe_code)]

pub mod error;
pub mod ios_bridge;
pub mod layout;
pub mod session;
pub mod types;

pub use error::FormaFfiError;
pub use ios_bridge::FormaIosSurfaceBridge;
pub use layout::{ForeignTextMeasurer, FormaLayoutEngine};
pub use session::{FfiActionHandler, FormaSession};
pub use types::{
    FfiActionIntent, FfiAlign, FfiAxRole, FfiCallbackEvent, FfiColor, FfiColorRole,
    FfiColorScheme, FfiContrastMode, FfiDisplay, FfiDragPhase, FfiEdgeInsets, FfiFlexDirection,
    FfiFlexWrap, FfiFoldPosture, FfiFoldState,
    FfiFrameReport, FfiIosAxElement, FfiJustify, FfiKey, FfiLayoutBox, FfiLayoutStyle,
    FfiModifiers, FfiNodeLayout, FfiOverflow, FfiOverlayKind, FfiPixelBuffer, FfiPlatform,
    FfiPoint, FfiPointerPhase, FfiRect, FfiResolvedTokens, FfiRiskTier, FfiSize, FfiSurfaceRole,
    FfiTextGeometrySnapshot, FfiThemeMode,
};

uniffi::setup_scaffolding!();

/// Return the `forma-uniffi` crate version and `FUIC` protocol version.
#[uniffi::export]
pub fn forma_uniffi_version() -> String {
    format!("{}+fuic-v2", env!("CARGO_PKG_VERSION"))
}

/// Compute the WCAG contrast ratio between two straight RGBA8 colors.
#[uniffi::export]
pub fn contrast_ratio(fg: FfiColor, bg: FfiColor) -> f32 {
    forma_design::contrast_ratio(fg.to_rgba(), bg.to_rgba())
}

/// Return the default safe-area insets (dp) for the given platform.
#[uniffi::export]
pub fn safe_area_insets(platform: FfiPlatform) -> FfiEdgeInsets {
    forma_design::SafeAreaInsets::for_platform(platform.into()).into()
}

//! `SPEC-03-AC4` & `SPEC-03-AC6` 设计系统与品牌策略验收测试。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::{
    APCA_BODY_MIN_LC, BrandOverlay, BrandStrategy, ColorScheme, ContrastMode, DefaultPack,
    DlpRegistry, PointerPrecision, apca_lc, enforce_hit_target, resolve_with_brand,
};
use forma_kernel::{AdaptiveEnvironment, ColorRole, Size};

#[test]
fn dlp_registry_loads_external_dtcg_and_rejects_unknown() {
    let mut registry = DlpRegistry::with_builtins();

    // Unknown pack MUST return explicit Err (never silent DefaultPack fallback).
    assert!(
        registry.resolve("unknown-pack").is_err(),
        "unknown pack must return Err"
    );
    assert!(registry.resolve_style("unknown-pack").is_err());

    // Load external W3C DTCG 2025.10 JSON at runtime.
    let dtcg = r##"{
        "$id": "acme-brand",
        "color": {
            "primary": { "$type": "color", "$value": "#7C3AED" },
            "background": { "$type": "color", "$value": "#F5F3FF" },
            "surface": { "$type": "color", "$value": "#FFFFFF" },
            "text": { "$type": "color", "$value": "#1E1B4B" },
            "border": { "$type": "color", "$value": "#DDD6FE" },
            "focus_ring": { "$type": "color", "$value": "{color.primary}" },
            "dark": {
                "background": { "$type": "color", "$value": "#0F0A1E" },
                "surface": { "$type": "color", "$value": "#1E1B4B" }
            }
        },
        "radius": {
            "md": { "$type": "dimension", "$value": "14px" }
        },
        "focus": {
            "style": { "$value": "double-ring" },
            "width": { "$type": "dimension", "$value": "3px" }
        },
        "anatomy": {
            "primary_modifier": { "$value": "cmd" },
            "scroll_physics": { "$value": "rubber-band" }
        }
    }"##;

    let id = registry
        .register_dtcg_json(dtcg)
        .expect("valid DTCG JSON must register");
    assert_eq!(id, "acme-brand");

    let pack = registry
        .resolve("acme-brand")
        .expect("registered pack resolves");
    let light_tokens = pack.resolve_tokens(&AdaptiveEnvironment {
        color_scheme: ColorScheme::Light,
        ..AdaptiveEnvironment::default()
    });
    assert_eq!(light_tokens.get(ColorRole::Accent), [0x7C, 0x3A, 0xED, 255]);
    assert_eq!(
        light_tokens.get(ColorRole::FocusRing),
        [0x7C, 0x3A, 0xED, 255],
        "DTCG alias {{color.primary}} must resolve"
    );
    assert_eq!(
        light_tokens.get(ColorRole::Background),
        [0xF5, 0xF3, 0xFF, 255]
    );

    let dark_tokens = pack.resolve_tokens(&AdaptiveEnvironment {
        color_scheme: ColorScheme::Dark,
        ..AdaptiveEnvironment::default()
    });
    assert_eq!(
        dark_tokens.get(ColorRole::Background),
        [0x0F, 0x0A, 0x1E, 255]
    );

    let style = registry
        .resolve_style("acme-brand")
        .expect("DTCG pack exposes StylePackage");
    assert!((style.radii().md - 14.0).abs() < 0.01);
    assert_eq!(
        style.focus_style().kind,
        forma_kernel::FocusKind::DoubleRing
    );
    assert_eq!(style.focus_style().width, 3);
    assert_eq!(
        style.anatomy().primary_modifier,
        forma_design::PrimaryModifier::Cmd
    );
    assert_eq!(
        style.anatomy().scroll_physics,
        forma_design::ScrollPhysics::RubberBand
    );

    // Invalid JSON and missing id are rejected cleanly.
    assert!(registry.register_dtcg_json("{\"color\":{}}").is_err());
    assert!(registry.register_dtcg_json("{invalid").is_err());
}

#[test]
fn brand_strategy_preserves_forced_colors_and_touch_floor() {
    let low_contrast_brand = BrandStrategy::BrandAdaptive(BrandOverlay {
        name: Some("LowContrastBrand".into()),
        background: Some([255, 255, 255, 255]),
        surface: Some([250, 250, 250, 255]),
        text: Some([235, 235, 235, 255]),
        border: Some([255, 255, 255, 0]),
        ..BrandOverlay::default()
    });

    // Even in Standard mode, APCA body contrast >= 75 MUST be enforced.
    let std_env = AdaptiveEnvironment {
        primary_pointer: PointerPrecision::Coarse,
        contrast_mode: ContrastMode::Standard,
        reduced_motion: true,
        ..AdaptiveEnvironment::default()
    };
    let std_resolved = resolve_with_brand(&DefaultPack, &low_contrast_brand, &std_env);
    let std_lc = apca_lc(
        std_resolved.tokens.get(ColorRole::Text),
        std_resolved.tokens.get(ColorRole::Background),
    )
    .abs();
    assert!(
        std_lc >= APCA_BODY_MIN_LC,
        "body APCA |Lc| must be >= {APCA_BODY_MIN_LC}, got {std_lc}"
    );
    assert_eq!(
        std_resolved.motion_ms, 0,
        "EI-05 reduced_motion zeroes motion"
    );

    // In ForcedColors mode, forced borders (>=2px), opaque colors, and APCA |Lc| >= 75 are mandatory.
    let forced_env = AdaptiveEnvironment {
        primary_pointer: PointerPrecision::Coarse,
        contrast_mode: ContrastMode::ForcedColors,
        ..AdaptiveEnvironment::default()
    };
    let forced = resolve_with_brand(&DefaultPack, &low_contrast_brand, &forced_env);
    assert!(forced.forced_high_contrast);
    assert!(forced.tokens.surface_border_width >= 2);
    for role in ColorRole::ALL {
        assert_eq!(
            forced.tokens.get(role)[3],
            255,
            "ForcedColors must be opaque"
        );
    }
    let forced_lc = apca_lc(
        forced.tokens.get(ColorRole::Text),
        forced.tokens.get(ColorRole::Background),
    )
    .abs();
    assert!(
        forced_lc >= APCA_BODY_MIN_LC,
        "ForcedColors APCA |Lc| must be >= {APCA_BODY_MIN_LC}, got {forced_lc}"
    );

    // EI-01: a tiny 12x12 requested button MUST still respect the 48dp touch floor on coarse pointer.
    let hit = enforce_hit_target(
        Size {
            width: 12.0,
            height: 12.0,
        },
        PointerPrecision::Coarse,
    );
    assert!(hit.width >= 48.0 && hit.height >= 48.0);
    assert!(forced.min_hit_target_dp >= 48.0);

    // BrandAdaptive preserves host OS anatomy (Apple Cmd/RubberBand).
    let apple = forma_design::AppleHigPack;
    let adapted = resolve_with_brand(&apple, &low_contrast_brand, &std_env);
    assert_eq!(adapted.anatomy, apple.anatomy());
    assert_eq!(adapted.focus_style.kind, apple.focus_style().kind);
}

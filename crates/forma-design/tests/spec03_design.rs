//! `SPEC-03-AC4` & `SPEC-03-AC6` 设计系统与统一 [`Theme`] 验收测试。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::{
    APCA_BODY_MIN_LC, ColorScheme, ContrastMode, ControlKind, ControlSkinSpec, ControlVisualState,
    FocusKind, MaterialTier, PartId, PartStyle, Platform, PointerPrecision, SurfaceRole, Theme,
    TriggerIntent, apca_lc, enforce_hit_target, load_dtcg_json, pack_spec,
};
use forma_kernel::{ActionIntent, AdaptiveEnvironment, ColorRole, Rect, SceneItem, Size};

#[test]
fn dtcg_spec_and_theme_resolve_and_reject_unknown_id() {
    // Unknown pack MUST return None (never silent fallback).
    assert!(pack_spec("unknown-pack").is_none());
    assert!(Theme::by_id("unknown-pack", ColorScheme::Light, ContrastMode::Standard).is_none());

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

    let spec = load_dtcg_json(dtcg).expect("valid DTCG JSON must parse");
    assert_eq!(spec.id, "acme-brand");

    let light_tokens = spec.resolve_for_env(&AdaptiveEnvironment {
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

    let dark_tokens = spec.resolve_for_env(&AdaptiveEnvironment {
        color_scheme: ColorScheme::Dark,
        ..AdaptiveEnvironment::default()
    });
    assert_eq!(
        dark_tokens.get(ColorRole::Background),
        [0x0F, 0x0A, 0x1E, 255]
    );

    let theme = Theme::from_pack_spec(
        &spec,
        Platform::MacOS,
        ColorScheme::Light,
        ContrastMode::Standard,
    );
    assert!((theme.radii.md - 14.0).abs() < 0.01);
    assert_eq!(theme.focus_style.kind, FocusKind::DoubleRing);
    assert_eq!(theme.focus_style.width, 3);
    assert_eq!(
        theme.anatomy.primary_modifier,
        forma_design::PrimaryModifier::Cmd
    );
    assert_eq!(
        theme.anatomy.scroll_physics,
        forma_design::ScrollPhysics::RubberBand
    );
    assert_eq!(
        Theme::default().tokens,
        pack_spec("default").expect("default spec").tokens()
    );
    assert_eq!(
        theme.tokens_for_tier(MaterialTier::Full),
        spec.resolve_tokens_for_tier(ColorScheme::Light, MaterialTier::Full)
    );
    assert!(
        theme
            .resolve_material(SurfaceRole::Elevated, MaterialTier::HighContrast)
            .border
            .is_some()
    );

    // Invalid JSON and missing id are rejected cleanly.
    assert!(load_dtcg_json("{\"color\":{}}").is_err());
    assert!(load_dtcg_json("{invalid").is_err());
}

#[test]
fn theme_enforces_ei01_ei02_ei05_ei07_invariants() {
    // Low-contrast surface/text override still enforces EI-02 APCA |Lc| >= 75.
    let mut low_contrast =
        Theme::for_platform(Platform::Web, ColorScheme::Light, ContrastMode::Standard)
            .with_surface([250, 250, 250, 255]);
    low_contrast.tokens.colors.text = [235, 235, 235, 255];
    let std_resolved = low_contrast.resolved_tokens();
    let std_lc = apca_lc(
        std_resolved.get(ColorRole::Text),
        std_resolved.get(ColorRole::Background),
    )
    .abs();
    assert!(
        std_lc >= APCA_BODY_MIN_LC,
        "body APCA |Lc| must be >= {APCA_BODY_MIN_LC}, got {std_lc}"
    );

    // EI-05: reduced_motion zeroes motion duration and spatial spring stiffness.
    let env = AdaptiveEnvironment {
        primary_pointer: PointerPrecision::Coarse,
        contrast_mode: ContrastMode::ForcedColors,
        color_scheme: ColorScheme::Dark,
        reduced_motion: true,
        ..AdaptiveEnvironment::default()
    };
    let forced_theme = Theme::for_environment(Platform::MacOS, &env);
    assert_eq!(forced_theme.control_skin, ControlSkinSpec::HighContrast);
    assert_eq!(forced_theme.tokens.motion.standard_ms, 0);
    assert_eq!(forced_theme.tokens.motion.emphasized_ms, 0);
    assert_eq!(forced_theme.tokens.physics.spatial.default.stiffness, 0);
    let forced = forced_theme.resolved_tokens();
    assert!(forced.surface_border_width >= 2);
    for role in ColorRole::ALL {
        assert_eq!(forced.get(role)[3], 255, "ForcedColors must be opaque");
    }
    let forced_lc = apca_lc(
        forced.get(ColorRole::Text),
        forced.get(ColorRole::Background),
    )
    .abs();
    assert!(
        forced_lc >= APCA_BODY_MIN_LC,
        "ForcedColors APCA |Lc| must be >= {APCA_BODY_MIN_LC}, got {forced_lc}"
    );

    // EI-01: preferred_control_size and enforce_hit_target honor coarse 48dp floor.
    let hit = enforce_hit_target(
        Size {
            width: 12.0,
            height: 12.0,
        },
        PointerPrecision::Coarse,
    );
    assert!(hit.width >= 48.0 && hit.height >= 48.0);
    let checkbox_coarse = forced_theme.preferred_control_size(
        ControlKind::Checkbox {
            checked: false,
            indeterminate: false,
        },
        PointerPrecision::Coarse,
    );
    assert!(checkbox_coarse.width >= 48.0 && checkbox_coarse.height >= 48.0);
    let checkbox_fine = forced_theme.preferred_control_size(
        ControlKind::Checkbox {
            checked: false,
            indeterminate: false,
        },
        PointerPrecision::Fine,
    );
    assert!(checkbox_fine.width >= 24.0 && checkbox_fine.height >= 24.0);

    // EI-07: destructive intents never allow default Enter/Space submit.
    assert!(!forma_design::allows_default_submit(
        ActionIntent::Destructive
    ));
    assert!(forma_design::allows_default_submit(ActionIntent::Primary));
}

#[test]
fn theme_part_overrides_and_skin_painting_compose_cleanly() {
    let header_style = PartStyle {
        fill: Some(ColorRole::Elevated),
        radius: Some(10.0),
        ..PartStyle::default()
    };
    let base = Theme::by_id(
        "apple-hig-macos",
        ColorScheme::Light,
        ContrastMode::Standard,
    )
    .expect("apple-hig-macos resolves")
    .with_part_style(PartId::Header, header_style);
    let patched = base
        .with_dtcg_json(r##"{ "color": { "primary": { "$value": "#0EA5E9" } } }"##)
        .expect("partial DTCG override succeeds");
    assert_eq!(patched.part_style(PartId::Header), Some(header_style));
    assert_eq!(patched.tokens.colors.accent, [0x0E, 0xA5, 0xE9, 255]);

    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 140.0,
        height: 36.0,
    };
    let fluent = Theme::for_platform(
        Platform::Windows,
        ColorScheme::Light,
        ContrastMode::Standard,
    );
    let m3 = Theme::for_platform(
        Platform::Android,
        ColorScheme::Light,
        ContrastMode::Standard,
    );
    let web = Theme::for_platform(Platform::Web, ColorScheme::Light, ContrastMode::Standard);

    // FluentUnderline: bottom-border TextInput + DoubleRing focus.
    let fluent_items = fluent.paint_control(
        ControlKind::TextInput {
            focused: true,
            has_value: false,
        },
        ControlVisualState::focused(),
        rect,
    );
    assert!(matches!(
        fluent_items[0],
        SceneItem::RoundedRect { border: None, .. }
    ));
    assert_eq!(fluent_items.len(), 4);

    // WebAdaptive: classic 4-sided TextInput border, single focus ring.
    let web_items = web.paint_control(
        ControlKind::TextInput {
            focused: true,
            has_value: false,
        },
        ControlVisualState::focused(),
        rect,
    );
    assert!(matches!(
        web_items[0],
        SceneItem::RoundedRect {
            border: Some(_),
            ..
        }
    ));
    assert_eq!(web_items.len(), 2);

    // MaterialExpressive: capsule Button + switch inner icon.
    let m3_btn = m3.paint_control(
        ControlKind::Button(TriggerIntent::Primary),
        ControlVisualState::rest(),
        rect,
    );
    assert!(m3_btn.iter().any(|item| matches!(
        item,
        SceneItem::RoundedRect { radii, .. } if (radii[0] - m3.radii.pill).abs() < f32::EPSILON
    )));
    let m3_sw = m3.paint_control(
        ControlKind::Switch { checked: true },
        ControlVisualState::rest(),
        Rect {
            x: 0.0,
            y: 0.0,
            width: 52.0,
            height: 32.0,
        },
    );
    assert_eq!(m3_sw.len(), 4);
}

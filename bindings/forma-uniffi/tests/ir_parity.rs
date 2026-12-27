//! Wire-level 1:1 parity tests between `forma-uniffi` v2 enums and `forma_runtime::ir_schema`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_kernel::{ActionIntent, ColorRole, Key, RiskTier, Role, SurfaceRole};
use forma_runtime::OverlayKind;
use forma_runtime::ir_schema::{
    ALL_AX_STATES_MASK, COLOR_ROLE_DISCRIMINANTS, KEY_DISCRIMINANTS, NODE_KIND_V2_DISCRIMINANTS,
    NodeKindV2, OVERLAY_KIND_DISCRIMINANTS, ROLE_DISCRIMINANTS, SURFACE_ROLE_DISCRIMINANTS,
    decode_action_intent, decode_ax_states, decode_color_role, decode_key, decode_node_kind_v2,
    decode_overlay_kind, decode_risk_tier, decode_role, decode_surface_role, encode_action_intent,
    encode_ax_states, encode_color_role, encode_key, encode_node_kind_v2, encode_overlay_kind,
    encode_risk_tier, encode_role, encode_surface_role,
};
use forma_uniffi::{
    FfiActionIntent, FfiAxRole, FfiColorRole, FfiKey, FfiOverlayKind, FfiRiskTier, FfiSurfaceRole,
    FfiViewNodeKindV2,
};

#[test]
fn ax_role_parity_covers_all_27_variants() {
    let all = [
        FfiAxRole::Generic,
        FfiAxRole::Button,
        FfiAxRole::TextInput,
        FfiAxRole::Switch,
        FfiAxRole::Checkbox,
        FfiAxRole::Radio,
        FfiAxRole::Link,
        FfiAxRole::Slider,
        FfiAxRole::Tab,
        FfiAxRole::TabPanel,
        FfiAxRole::Dialog,
        FfiAxRole::Image,
        FfiAxRole::Text,
        FfiAxRole::Heading,
        FfiAxRole::List,
        FfiAxRole::ListItem,
        FfiAxRole::Navigation,
        FfiAxRole::ProgressBar,
        FfiAxRole::Alert,
        FfiAxRole::Menu,
        FfiAxRole::MenuItem,
        FfiAxRole::Tree,
        FfiAxRole::Grid,
        FfiAxRole::ComboBox,
        FfiAxRole::Tooltip,
        FfiAxRole::TabList,
        FfiAxRole::Status,
    ];
    assert_eq!(all.len(), 27);
    assert_eq!(ROLE_DISCRIMINANTS.len(), 27);

    for (idx, ffi_role) in all.iter().copied().enumerate() {
        let kernel_role: Role = ffi_role.into();
        let roundtrip: FfiAxRole = kernel_role.into();
        assert_eq!(roundtrip, ffi_role);
        let wire = encode_role(kernel_role);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_role(wire).unwrap(), kernel_role);
    }
}

#[test]
fn color_role_parity_covers_all_13_variants() {
    let all = [
        FfiColorRole::Background,
        FfiColorRole::Surface,
        FfiColorRole::Elevated,
        FfiColorRole::Text,
        FfiColorRole::TextMuted,
        FfiColorRole::Accent,
        FfiColorRole::OnAccent,
        FfiColorRole::Danger,
        FfiColorRole::Border,
        FfiColorRole::FocusRing,
        FfiColorRole::Success,
        FfiColorRole::Warning,
        FfiColorRole::Info,
    ];
    assert_eq!(all.len(), 13);
    assert_eq!(COLOR_ROLE_DISCRIMINANTS.len(), 13);

    for (idx, ffi_role) in all.iter().copied().enumerate() {
        let kernel_role: ColorRole = ffi_role.into();
        let roundtrip: FfiColorRole = kernel_role.into();
        assert_eq!(roundtrip, ffi_role);
        let wire = encode_color_role(kernel_role);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_color_role(wire).unwrap(), kernel_role);
    }
}

#[test]
fn surface_role_parity_covers_all_5_variants() {
    let all = [
        FfiSurfaceRole::Canvas,
        FfiSurfaceRole::Elevated,
        FfiSurfaceRole::Chrome,
        FfiSurfaceRole::Transient,
        FfiSurfaceRole::Scrim,
    ];
    assert_eq!(all.len(), 5);
    assert_eq!(SURFACE_ROLE_DISCRIMINANTS.len(), 5);

    for (idx, ffi_role) in all.iter().copied().enumerate() {
        let kernel_role: SurfaceRole = ffi_role.into();
        let roundtrip: FfiSurfaceRole = kernel_role.into();
        assert_eq!(roundtrip, ffi_role);
        let wire = encode_surface_role(kernel_role);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_surface_role(wire).unwrap(), kernel_role);
    }
}

#[test]
fn key_parity_covers_all_12_variants() {
    let all = [
        FfiKey::Tab,
        FfiKey::Enter,
        FfiKey::Space,
        FfiKey::Escape,
        FfiKey::ArrowUp,
        FfiKey::ArrowDown,
        FfiKey::ArrowLeft,
        FfiKey::ArrowRight,
        FfiKey::Home,
        FfiKey::End,
        FfiKey::Backspace,
        FfiKey::Delete,
    ];
    assert_eq!(all.len(), 12);
    assert_eq!(KEY_DISCRIMINANTS.len(), 12);

    for (idx, ffi_key) in all.iter().copied().enumerate() {
        let kernel_key: Key = ffi_key.into();
        let roundtrip: FfiKey = kernel_key.into();
        assert_eq!(roundtrip, ffi_key);
        let wire = encode_key(kernel_key);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_key(wire).unwrap(), kernel_key);
    }
}

#[test]
fn overlay_kind_parity_covers_all_5_variants() {
    let all = [
        FfiOverlayKind::Modal,
        FfiOverlayKind::Popover,
        FfiOverlayKind::Sheet,
        FfiOverlayKind::Tooltip,
        FfiOverlayKind::Toast,
    ];
    assert_eq!(all.len(), 5);
    assert_eq!(OVERLAY_KIND_DISCRIMINANTS.len(), 5);

    for (idx, ffi_kind) in all.iter().copied().enumerate() {
        let engine_kind: OverlayKind = ffi_kind.into();
        let roundtrip: FfiOverlayKind = engine_kind.into();
        assert_eq!(roundtrip, ffi_kind);
        let wire = encode_overlay_kind(engine_kind);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_overlay_kind(wire).unwrap(), engine_kind);
    }
}

#[test]
fn view_node_kind_v2_parity_covers_all_7_variants() {
    let all = [
        FfiViewNodeKindV2::View,
        FfiViewNodeKindV2::Text,
        FfiViewNodeKindV2::Button,
        FfiViewNodeKindV2::Input,
        FfiViewNodeKindV2::Checkbox,
        FfiViewNodeKindV2::Radio,
        FfiViewNodeKindV2::Overlay,
    ];
    assert_eq!(all.len(), 7);
    assert_eq!(NODE_KIND_V2_DISCRIMINANTS.len(), 7);

    for (idx, ffi_kind) in all.iter().copied().enumerate() {
        let ir_kind: NodeKindV2 = ffi_kind.into();
        let roundtrip: FfiViewNodeKindV2 = ir_kind.into();
        assert_eq!(roundtrip, ffi_kind);
        let wire = encode_node_kind_v2(ir_kind);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_node_kind_v2(wire).unwrap(), ir_kind);
    }
}

#[test]
fn action_intent_parity_covers_all_3_variants() {
    let all = [
        FfiActionIntent::Primary,
        FfiActionIntent::Secondary,
        FfiActionIntent::Destructive,
    ];
    assert_eq!(all.len(), 3);

    for (idx, ffi_intent) in all.iter().copied().enumerate() {
        let kernel_intent: ActionIntent = ffi_intent.into();
        let roundtrip: FfiActionIntent = kernel_intent.into();
        assert_eq!(roundtrip, ffi_intent);
        let wire = encode_action_intent(kernel_intent);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_action_intent(wire).unwrap(), kernel_intent);
    }
}

#[test]
fn risk_tier_parity_covers_all_3_variants() {
    let all = [
        FfiRiskTier::ReadOnly,
        FfiRiskTier::ReversibleMutation,
        FfiRiskTier::Destructive,
    ];
    assert_eq!(all.len(), 3);

    for (idx, ffi_tier) in all.iter().copied().enumerate() {
        let kernel_tier: RiskTier = ffi_tier.into();
        let roundtrip: FfiRiskTier = kernel_tier.into();
        assert_eq!(roundtrip, ffi_tier);
        let wire = encode_risk_tier(kernel_tier);
        assert_eq!(usize::from(wire), idx);
        assert_eq!(decode_risk_tier(wire).unwrap(), kernel_tier);
    }
}

#[test]
fn ax_states_mask_is_0x3fff_and_rejects_reserved_bits() {
    assert_eq!(ALL_AX_STATES_MASK, 0x3FFF);
    let decoded = decode_ax_states(ALL_AX_STATES_MASK).unwrap();
    assert_eq!(encode_ax_states(decoded), ALL_AX_STATES_MASK);
    assert!(decode_ax_states(1 << 14).is_err());
    assert!(decode_ax_states(1 << 15).is_err());
}

//! Behavior tests for the {{SLICE}} authentication form recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::FieldKind;

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use recipe::state::{AuthFormState, auth_form_schema};

#[test]
fn auth_form_schema_toggles_secret_and_mfa_otp() {
    let mut state = AuthFormState::new();
    let initial = auth_form_schema(&state);
    assert_eq!(initial.fields.len(), 2);
    assert!(matches!(
        initial.fields[1].kind,
        FieldKind::Text { secret: true, .. }
    ));

    state.toggle_password_visibility();
    state.set_mfa_required(true);
    let mfa = auth_form_schema(&state);
    assert_eq!(mfa.fields.len(), 3);
    assert!(matches!(
        mfa.fields[1].kind,
        FieldKind::Text { secret: false, .. }
    ));
    assert!(matches!(mfa.fields[2].kind, FieldKind::Otp { digits: 6 }));
}

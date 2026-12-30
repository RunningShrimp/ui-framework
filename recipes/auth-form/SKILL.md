# {{SLICE}} (`auth-form`)

Ejectable Tier-3 schema-driven authentication recipe installed via `forma add auth-form`.

## Exports

- `AuthFormState`: tracks password masking (`show_password`) and MFA/OTP step (`mfa_required`).
- `auth_form_schema`: constructs the `FormSchema` covering `Email`, `Text` (secret toggle), and `Otp` (6 digits).
- `AuthFormView`: wraps `AutoForm` with password visibility and MFA step toggle controls.

## Wiring

Create a `FormController::new(&cx, auth_form_schema(&state))` and pass it into `AuthFormView::new`.
Bind `auth:password:toggle` and `auth:mfa:toggle` to mutate `AuthFormState` and rebuild the schema.

## Running Behavior Tests After Ejection

`forma add` ejects `behavior_test.rs` to `tests/{{SLICE}}_behavior.rs`. Replace `#[path = "mod.rs"]` with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;` with `use <your_crate>::features::{{SLICE}} as recipe;`) so the standalone integration test resolves your ejected module.

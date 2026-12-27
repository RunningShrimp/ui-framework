//! State and schema definition for the {{SLICE}} authentication form recipe.

use forma_design::{FieldKind, FieldSchema, FormSchema, FormValue, SyncRule, TextFormat};
use forma_kernel::ActionIntent;

/// Local UI state controlling password masking and the optional MFA/OTP step.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AuthFormState {
    /// When `true`, password characters are revealed instead of masked.
    pub show_password: bool,
    /// When `true`, the 6-digit MFA/OTP verification field is included.
    pub mfa_required: bool,
}

impl AuthFormState {
    /// Create default sign-in state (password hidden, MFA step off).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle plaintext visibility for the password field.
    pub fn toggle_password_visibility(&mut self) {
        self.show_password = !self.show_password;
    }

    /// Toggle whether the 6-digit MFA/OTP verification field is shown.
    pub fn set_mfa_required(&mut self, required: bool) {
        self.mfa_required = required;
    }
}

/// Build the canonical [`FormSchema`] driving `AutoForm` and Draft 2020-12 export.
#[must_use]
pub fn auth_form_schema(state: &AuthFormState) -> FormSchema {
    let mut fields = vec![
        FieldSchema {
            path: String::from("email"),
            label: String::from("Email"),
            helper: Some(String::from("Work or personal email address")),
            kind: FieldKind::Email,
            default_value: FormValue::Text(String::new()),
            rules: vec![SyncRule::Required, SyncRule::Format(TextFormat::Email)],
            async_check_id: None,
        },
        FieldSchema {
            path: String::from("password"),
            label: String::from("Password"),
            helper: Some(String::from("Minimum 8 characters")),
            kind: FieldKind::Text {
                multiline: false,
                secret: !state.show_password,
                placeholder: Some(String::from("Enter password")),
            },
            default_value: FormValue::Text(String::new()),
            rules: vec![SyncRule::Required, SyncRule::MinLen(8)],
            async_check_id: None,
        },
    ];

    if state.mfa_required {
        fields.push(FieldSchema {
            path: String::from("otp"),
            label: String::from("Verification code"),
            helper: Some(String::from("6-digit code from your authenticator app")),
            kind: FieldKind::Otp { digits: 6 },
            default_value: FormValue::Text(String::new()),
            rules: vec![
                SyncRule::Required,
                SyncRule::MinLen(6),
                SyncRule::MaxLen(6),
                SyncRule::Format(TextFormat::DigitsOnly),
            ],
            async_check_id: None,
        });
    }

    FormSchema {
        id: String::from("auth"),
        title: Some(if state.mfa_required {
            String::from("Verify your identity")
        } else {
            String::from("Sign in")
        }),
        fields,
        cross_rules: Vec::new(),
        submit_intent: ActionIntent::Primary,
        submit_label: if state.mfa_required {
            String::from("Verify code")
        } else {
            String::from("Sign in")
        },
        require_confirm_phrase: None,
    }
}

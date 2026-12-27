//! View builder for the {{SLICE}} schema-driven authentication form recipe.

use forma_design::TriggerIntent;
use forma_kernel::ColorRole;
use forma_rust_dsl::prelude::{AutoForm, Button, Card, Element, FormController, Text, View};
use forma_rust_dsl::{Align, Justify};

use super::state::AuthFormState;

/// Authentication card wrapping [`AutoForm`] with password visibility and MFA step controls.
#[derive(Clone)]
pub struct AuthFormView {
    /// Bound `FormController` created from `auth_form_schema`.
    pub controller: FormController,
    /// Password visibility and MFA UI flags.
    pub state: AuthFormState,
    /// Action prefix for password toggle and MFA controls.
    pub action_prefix: String,
}

impl std::fmt::Debug for AuthFormView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthFormView")
            .field("schema_id", &self.controller.schema().id)
            .field("state", &self.state)
            .field("action_prefix", &self.action_prefix)
            .finish()
    }
}

impl AuthFormView {
    /// Create a new authentication form view.
    #[must_use]
    pub fn new(controller: FormController, state: AuthFormState) -> Self {
        Self {
            controller,
            state,
            action_prefix: String::from("auth"),
        }
    }

    /// Override the action prefix used for visibility and MFA toggle controls.
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = prefix.into();
        self
    }

    /// Expand into a bordered card containing helper toggles and the `AutoForm`.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let toggle_pw = Button::new(if self.state.show_password {
            "Hide password"
        } else {
            "Show password"
        })
        .variant(TriggerIntent::Subtle)
        .action(format!("{}:password:toggle", self.action_prefix));

        let toggle_mfa = Button::new(if self.state.mfa_required {
            "Back to password"
        } else {
            "Use MFA code"
        })
        .variant(TriggerIntent::Secondary)
        .action(format!("{}:mfa:toggle", self.action_prefix));

        let controls = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .flex_wrap(true)
            .push(toggle_pw)
            .push(toggle_mfa);

        let form = AutoForm::new(self.controller.clone()).gap(12.0);
        let subtitle = if self.state.mfa_required {
            "Enter the 6-digit OTP code from your authenticator."
        } else {
            "Sign in using your email and password."
        };

        Card::new("Authentication")
            .push(Text::caption(subtitle).color_role(ColorRole::TextMuted))
            .push(form.to_element())
            .push(controls)
            .to_element()
    }
}

impl From<AuthFormView> for View {
    fn from(value: AuthFormView) -> Self {
        View::Element(value.to_element())
    }
}

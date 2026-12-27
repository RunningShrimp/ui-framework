//! Schema-driven authentication form recipe (`FormSchema` + `AutoForm` + password toggle + MFA/OTP).
//!
//! Feature slice: {{SLICE}}

pub mod state;
pub mod view;

pub use state::{AuthFormState, auth_form_schema};
pub use view::AuthFormView;

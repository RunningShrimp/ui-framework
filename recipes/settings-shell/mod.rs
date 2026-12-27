//! System Settings & Onboarding domain recipe (`SettingsSection`, `SettingsRow`, `Wizard`).
//!
//! Feature slice: {{SLICE}}

pub mod state;
pub mod view;

pub use state::SettingsShellState;
pub use view::{SettingsRow, SettingsSection, Wizard};

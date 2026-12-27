//! Behavior tests for the {{SLICE}} settings-shell recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `super::` with
// `use <your_crate>::features::{{SLICE}}::{state, view};`.
use super::state::SettingsShellState;
use super::view::{SettingsRow, SettingsSection, Wizard};
use forma_rust_dsl::prelude::{Button, Text, View};

#[test]
fn settings_shell_state_clamps_steps() {
    let mut state = SettingsShellState::new(3);
    assert_eq!(state.current_step, 0);
    state.prev_step();
    assert_eq!(state.current_step, 0);
    state.next_step();
    state.next_step();
    state.next_step();
    assert_eq!(state.current_step, 2);
}

#[test]
fn settings_section_and_wizard_build_valid_views() {
    let section = SettingsSection::new("Workspace")
        .push(SettingsRow::new("Region", "Primary cluster", Button::new("Change")).stacked(true));
    let _section_view = View::from(section);
    let wizard = Wizard::new("Setup", ["Profile", "Security", "Ready"], 1)
        .body(Text::caption("Configure defaults"))
        .actions("wiz:back", "wiz:skip", "wiz:next");
    let _wizard_view = View::from(wizard);
}
